//! Explicit capture and reopen test. Never print or persist household audio.
use audio::{
    Capture, Device, DeviceError, Event, Frame, OrderedError, OrderedFault, OrderedStream,
    SAMPLES_PER_BLOCK,
};
use messaging::{DeliveryError, Rejected};
use std::sync::mpsc::sync_channel;
use std::time::{Duration, Instant};

const BLOCKS: u64 = 4;

fn fixture_samples(first_sample: u64, samples: &[i16]) -> bool {
    samples.iter().enumerate().all(|(index, sample)| {
        let position = first_sample + index as u64;
        let expected = ((position * 251) % 65536) as i32 - 32768;
        *sample == expected as i16
    })
}

fn main() {
    let verify_fixture = std::env::args().any(|arg| arg == "--verify-fixture");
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
        for block in 0..BLOCKS {
            let Frame { first_sample, .. } = capture
                .read(Instant::now() + Duration::from_secs(1), &mut samples)
                .expect("read a complete microphone block");
            assert_eq!(first_sample, block * SAMPLES_PER_BLOCK as u64);
            if verify_fixture {
                assert!(fixture_samples(first_sample, &samples));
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
    let mut stream = audio::ordered(move |event| match event {
        Event::Block(block) => {
            if block.first_sample != accepted * SAMPLES_PER_BLOCK as u64
                || (verify_fixture && !fixture_samples(block.first_sample, &block.samples))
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
}
