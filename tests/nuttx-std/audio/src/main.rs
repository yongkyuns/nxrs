//! Explicit capture and reopen test. Never print or persist household audio.
use audio::{
    Capture, Device, DeviceError, Event, Frame, OrderedError, OrderedFault, OrderedStream,
    SAMPLES_PER_BLOCK,
};
use messaging::{DeliveryError, Rejected};
use std::sync::mpsc::sync_channel;
use std::time::{Duration, Instant};

const BLOCKS: u64 = 4;

fn fixture_samples(first_sample: u64, samples: &[i16], origin: i16) -> bool {
    samples.iter().enumerate().all(|(index, sample)| {
        let position = first_sample + index as u64;
        let expected = ((position * 251 + (origin as i32 + 32768) as u64) % 65536) as i32 - 32768;
        *sample == expected as i16
    })
}

fn resumed_fixture(previous: i16, delivered: u64, next: i16) -> bool {
    // Three warmup blocks and at most three completed, undelivered DMA buffers.
    (delivered + 3..=delivered + 6)
        .any(|blocks| fixture_samples(blocks * SAMPLES_PER_BLOCK as u64, &[next], previous))
}

fn main() {
    let verify_fixture = std::env::args().any(|arg| arg == "--verify-fixture");
    let pdm_qualification = std::env::args().any(|arg| arg == "--pdm-qualification");
    let mut previous_origin = i16::MIN;
    for cycle in 0..2 {
        let mut capture = device::audio::primary_audio()
            .open()
            .expect("open microphone capture");
        assert!(matches!(audio::open(), Err(DeviceError::Busy)));
        let mut competing = device::audio::primary_audio()
            .ordered(|_| Ok(()))
            .expect("start competing ordered capture");
        assert_eq!(
            competing.join(),
            Err(OrderedError::Interrupted {
                fault: OrderedFault::Capture {
                    next_sample: 0,
                    error: DeviceError::Busy,
                },
                retirement: None,
            })
        );
        let mut samples = [0; SAMPLES_PER_BLOCK];
        let mut origin = i16::MIN;
        for block in 0..BLOCKS {
            let Frame { first_sample, .. } = capture
                .read(Instant::now() + Duration::from_secs(1), &mut samples)
                .expect("read a complete microphone block");
            assert_eq!(first_sample, block * SAMPLES_PER_BLOCK as u64);
            if verify_fixture {
                if pdm_qualification && block == 0 {
                    origin = samples[0];
                    if cycle == 0 {
                        // The hardware driver discards three microphone warmup blocks.
                        let expected = ((3 * SAMPLES_PER_BLOCK * 251) % 65536) as i32 - 32768;
                        assert_eq!(origin, expected as i16);
                    } else {
                        assert!(resumed_fixture(previous_origin, BLOCKS, origin));
                    }
                    previous_origin = origin;
                }
                assert!(fixture_samples(first_sample, &samples, origin));
            }
        }
        capture
            .stop(Instant::now() + Duration::from_secs(1))
            .expect("retire the microphone and every buffer");
        println!(
            "audio-capture: session {} returned four full blocks and stopped",
            cycle + 1
        );
    }
    // Admit four complete blocks and deliberately reject the fifth. The
    // callback retains only a count and publishes the terminal notification.
    let (terminal, result) = sync_channel(1);
    let mut accepted = 0;
    let mut origin = i16::MIN;
    let mut stream = audio::ordered(move |event| match event {
        Event::Block(block) => {
            if pdm_qualification && accepted == 0 {
                origin = block.samples[0];
                if verify_fixture && !resumed_fixture(previous_origin, BLOCKS, origin) {
                    return Err(Rejected {
                        value: event,
                        error: DeliveryError::Closed,
                    });
                }
            }
            if block.first_sample != accepted * SAMPLES_PER_BLOCK as u64
                || (verify_fixture && !fixture_samples(block.first_sample, &block.samples, origin))
            {
                return Err(Rejected {
                    value: event,
                    error: DeliveryError::Closed,
                });
            }
            if accepted == BLOCKS {
                return Err(Rejected {
                    value: event,
                    error: DeliveryError::Full,
                });
            }
            accepted += 1;
            Ok(())
        }
        Event::Failed(fault) => {
            let _ = terminal.try_send(fault);
            Ok(())
        }
    })
    .expect("start ordered capture");
    let expected = OrderedFault::Delivery {
        first_sample: BLOCKS * SAMPLES_PER_BLOCK as u64,
        error: DeliveryError::Full,
    };
    assert_eq!(
        result.recv_timeout(Duration::from_secs(2)).unwrap(),
        expected
    );
    assert_eq!(
        stream.join(),
        Err(OrderedError::Interrupted {
            fault: expected,
            retirement: None
        })
    );
    let mut reopened = audio::open().expect("reopen after ordered rejection");
    reopened
        .stop(Instant::now() + Duration::from_secs(1))
        .expect("stop reopened microphone");
    println!("audio-capture: ordered blocks verified, rejection retained, reopened");
    if pdm_qualification {
        qualify_pdm(verify_fixture);
    }
}

fn qualify_pdm(verify_fixture: bool) {
    const BLOCKS: u64 = 250;
    let mut capture = audio::open().unwrap();
    let mut samples = [0; SAMPLES_PER_BLOCK];
    let first = capture
        .read(Instant::now() + Duration::from_secs(1), &mut samples)
        .unwrap();
    assert_eq!(first.first_sample, 0);
    let origin = samples[0];
    let mut previous = first.observed_at;
    let mut max_gap = Duration::ZERO;
    if verify_fixture {
        assert!(fixture_samples(0, &samples, origin));
    }
    for index in 1..BLOCKS {
        let frame = capture
            .read(Instant::now() + Duration::from_secs(1), &mut samples)
            .unwrap();
        assert_eq!(frame.first_sample, index * SAMPLES_PER_BLOCK as u64);
        if verify_fixture {
            assert!(fixture_samples(frame.first_sample, &samples, origin));
        }
        max_gap = max_gap.max(frame.observed_at.duration_since(previous));
        previous = frame.observed_at;
    }
    let hz = (BLOCKS - 1) as f64 / previous.duration_since(first.observed_at).as_secs_f64();
    println!("audio-capture: {hz:.3} blocks/s, largest completion gap {max_gap:?}");
    assert!((49.5..=50.5).contains(&hz) && max_gap < Duration::from_millis(40));

    // Deliberately withhold the consumer for longer than all DMA buffers can hold.
    std::thread::sleep(Duration::from_millis(160));
    let mut terminal = false;
    let mut delivered = BLOCKS;
    for _ in 0..=3 {
        match capture.read(Instant::now() + Duration::from_secs(1), &mut samples) {
            Ok(frame) => {
                assert_eq!(frame.first_sample, delivered * SAMPLES_PER_BLOCK as u64);
                if verify_fixture {
                    assert!(fixture_samples(frame.first_sample, &samples, origin));
                }
                delivered += 1;
            }
            Err(DeviceError::Io) => {
                terminal = true;
                break;
            }
            Err(error) => panic!("unexpected starvation result: {error:?}"),
        }
    }
    assert!(terminal, "DMA starvation must terminate the session");
    capture
        .stop(Instant::now() + Duration::from_secs(1))
        .unwrap();
    let mut reopened = audio::open().unwrap();
    let frame = reopened
        .read(Instant::now() + Duration::from_secs(1), &mut samples)
        .unwrap();
    assert_eq!(frame.first_sample, 0);
    if verify_fixture {
        assert!(resumed_fixture(origin, delivered, samples[0]));
        assert!(fixture_samples(0, &samples, samples[0]));
    }
    reopened
        .stop(Instant::now() + Duration::from_secs(1))
        .unwrap();
    println!("audio-capture: starvation reported, native capture reopened");
}
