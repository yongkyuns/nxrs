use super::*;
use messaging::{DeliveryError, Rejected};
use peripheral::ppg::{Drain, Error};

const CONFIG: AppliedConfig = AppliedConfig {
    sample_interval_us: 20_000,
    delivery_interval_us: 80_000,
};

struct Step {
    samples: &'static [f32],
    more: bool,
    watermark: Option<usize>,
    before: u64,
    after: u64,
}

struct Source<'a> {
    steps: &'a [Step],
    cancel: Option<&'a AtomicBool>,
}
impl Ppg for Source<'_> {
    type Settings = ();
    const RESET_DELAY_US: u32 = 1_000;
    fn reset(&mut self) -> Result<(), Error> {
        Ok(())
    }
    fn configure(&mut self, _: ()) -> Result<AppliedConfig, Error> {
        Ok(CONFIG)
    }
    fn start(&mut self) -> Result<(), Error> {
        Ok(())
    }
    fn stop(&mut self) -> Result<(), Error> {
        Ok(())
    }

    fn read_fifo(&mut self, _: impl FnMut() -> u64, out: &mut [f32]) -> Result<Drain, Error> {
        let (step, rest) = self.steps.split_first().expect("unexpected FIFO drain");
        self.steps = rest;
        out[..step.samples.len()].copy_from_slice(step.samples);
        if let Some(stop) = self.cancel {
            stop.store(true, Ordering::Release);
        }
        Ok(Drain {
            samples: step.samples.len(),
            remaining: step.more,
            watermark_sample: step.watermark,
            observed_before_us: step.before,
            observed_after_us: step.after,
        })
    }
}

#[test]
fn partial_fifo_and_delayed_irq_keep_one_contiguous_device_clock() {
    let mut capture = Capture::new(CONFIG).unwrap();
    let stop = AtomicBool::new(false);
    let steps = [
        Step {
            samples: &[0.1, 0.2, 0.3, 0.4],
            more: true,
            watermark: Some(3),
            before: 1_039_000,
            after: 1_039_200,
        },
        Step {
            samples: &[0.5, 0.6],
            more: false,
            watermark: None,
            before: 1_041_000,
            after: 1_041_200,
        },
        Step {
            samples: &[0.7, 0.8, 0.9, 1.0],
            more: false,
            watermark: Some(3),
            before: 1_121_000,
            after: 1_121_200,
        },
    ];
    let mut source = Source {
        steps: &steps,
        cancel: None,
    };
    let mut samples = Vec::new();
    let mut sink = |event| {
        let Event::Sample(sample) = event else {
            panic!("unexpected fault")
        };
        samples.push(sample);
        Ok(())
    };
    assert_eq!(
        capture.drain(
            &mut source,
            Wake::Interrupt { edge_us: 1_000_000 },
            &stop,
            || 0,
            &mut sink
        ),
        Ok(6)
    );
    assert_eq!(
        capture.drain(
            &mut source,
            Wake::Interrupt { edge_us: 1_120_000 },
            &stop,
            || 0,
            &mut sink
        ),
        Ok(4)
    );
    assert!(source.steps.is_empty());
    assert_eq!(
        samples.iter().map(|s| s.sequence).collect::<Vec<_>>(),
        (0..10).collect::<Vec<_>>()
    );
    assert!(samples
        .windows(2)
        .all(|samples| samples[1].timestamp_us - samples[0].timestamp_us == 20_000));
    assert_eq!(samples[0].timestamp_us, 930_000);
    assert_eq!(samples[9].timestamp_us, 1_110_000);
    assert_eq!(samples[9].relative_intensity, 1.0);
    assert!(samples.iter().all(|s| s.timestamp_uncertainty_us >= 20_000));
}

#[test]
fn periodic_capture_cancellation_and_rejected_delivery_are_explicit() {
    let steps = [
        Step {
            samples: &[0.2, 0.3],
            more: true,
            watermark: None,
            before: 100_000,
            after: 100_100,
        },
        Step {
            samples: &[0.4, 0.5],
            more: false,
            watermark: None,
            before: 100_200,
            after: 100_300,
        },
    ];
    let stop = AtomicBool::new(false);
    let mut capture = Capture::new(CONFIG).unwrap();
    let mut source = Source {
        steps: &steps,
        cancel: Some(&stop),
    };
    assert_eq!(
        capture.drain(&mut source, Wake::Periodic, &stop, || 0, &mut |_| panic!(
            "cancelled capture delivered data"
        )),
        Ok(0)
    );
    assert_eq!(source.steps.len(), 1);
    assert_eq!(capture.next_sequence(), 0);

    stop.store(false, Ordering::Release);
    let mut source = Source {
        steps: &steps,
        cancel: None,
    };
    let mut received = Vec::new();
    assert_eq!(
        capture.drain(&mut source, Wake::Periodic, &stop, || 0, &mut |event| {
            let Event::Sample(sample) = event else {
                panic!("unexpected fault")
            };
            if sample.sequence == 1 {
                Err(Rejected {
                    value: event,
                    error: DeliveryError::Full,
                })
            } else {
                received.push(sample);
                Ok(())
            }
        }),
        Err(DeviceError::Delivery(DeliveryError::Full))
    );
    assert_eq!(received.len(), 1);
    assert_eq!(received[0].timestamp_us, 30_250);
    assert_eq!(capture.next_sequence(), 1);
    assert!(source.steps.is_empty());
}

#[test]
fn irq_without_watermark_cannot_publish_estimated_periodic_data() {
    let mut capture = Capture::new(CONFIG).unwrap();
    let mut source = Source {
        steps: &[Step {
            samples: &[0.4],
            more: false,
            watermark: None,
            before: 100_000,
            after: 100_100,
        }],
        cancel: None,
    };
    assert_eq!(
        capture.drain(
            &mut source,
            Wake::Interrupt { edge_us: 99_000 },
            &AtomicBool::new(false),
            || 0,
            &mut |_| panic!("missing timestamp admitted")
        ),
        Err(DeviceError::Timing)
    );
    assert_eq!(capture.next_sequence(), 0);
}
