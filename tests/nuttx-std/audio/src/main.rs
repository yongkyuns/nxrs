//! Explicit capture and reopen test. Never print or persist household audio.
use audio::{
    Capture, Device, DeviceError, Frame, OrderedError, OrderedFault, OrderedStream,
    SAMPLES_PER_BLOCK,
};
use std::time::{Duration, Instant};

fn main() {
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
        for block in 0..4 {
            let Frame { first_sample, .. } = capture
                .read(Instant::now() + Duration::from_secs(1), &mut samples)
                .expect("read a complete microphone block");
            assert_eq!(first_sample, block * SAMPLES_PER_BLOCK as u64);
        }
        capture
            .stop(Instant::now() + Duration::from_secs(1))
            .expect("retire the microphone and every buffer");
        println!(
            "audio-capture: session {} returned four full blocks and stopped",
            cycle + 1
        );
    }
}
