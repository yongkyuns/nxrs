//! Optional navigation runs on one computation worker, independent of drawing.

use navigation::observations::{Measurement, SensorFault};
use navigation::{
    EstimatorConfig, FusionConfig, FusionHandle, FusionInputs, FusionService, FusionSnapshot,
    FusionStats, Submit,
};
use std::io;
use std::sync::mpsc::TryRecvError;
use std::time::{Duration, Instant};
use text::FixedDecimal;

const LOG_INTERVAL: Duration = Duration::from_secs(1);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Mode {
    Primary,
    Dual,
}

impl Mode {
    fn config(self, secondary_present: bool) -> io::Result<FusionConfig> {
        if self == Self::Dual && !secondary_present {
            return Err(io::ErrorKind::Unsupported.into());
        }
        Ok(FusionConfig {
            secondary: (self == Self::Dual).then(EstimatorConfig::default),
            fresh_for: crate::tracker::IMU_FRESH,
            ..FusionConfig::default()
        })
    }
}

pub(super) struct Fusion {
    handle: FusionHandle,
    inputs: FusionInputs,
    latest: Option<FusionSnapshot>,
    output_capacity: usize,
    next_log: Instant,
}

impl Fusion {
    // Keep setup and the retained snapshot off the small display-task frame.
    #[inline(never)]
    pub(super) fn start(
        mode: Mode,
        secondary_present: bool,
        wake: impl FnMut() + Send + 'static,
    ) -> io::Result<(Box<Self>, FusionInputs)> {
        let config = mode.config(secondary_present)?;
        let output_capacity = config.output_capacity;
        let (service, inputs) = FusionService::with_config(config);
        let handle = service.start_with_wake(wake)?;
        Ok((
            Box::new(Self {
                handle,
                inputs: inputs.clone(),
                latest: None,
                output_capacity,
                next_log: Instant::now(),
            }),
            inputs,
        ))
    }

    /// Bounded draining shares the application owner's existing wait point.
    /// True asks it to dispatch again before sleeping; publication can continue
    /// while this drains, so a wake alone cannot describe all retained work.
    #[inline(never)]
    pub(super) fn poll(&mut self) -> io::Result<bool> {
        if let Some(snapshot) = &mut self.latest {
            self.handle.refresh(snapshot);
        }
        for _ in 0..self.output_capacity {
            match self.handle.try_recv() {
                Ok(snapshot) => self.latest = Some(snapshot),
                Err(TryRecvError::Empty) => return Ok(false),
                Err(TryRecvError::Disconnected) => return Err(io::ErrorKind::BrokenPipe.into()),
            }
        }
        Ok(true)
    }

    /// Navigation records use the existing RAM log. Limit their rate because
    /// the relay drains at most 96 bytes per 100 ms alongside other diagnostics.
    #[inline(never)]
    pub(super) fn report(&mut self, now: Instant) {
        if now < self.next_log {
            return;
        }
        let Some(snapshot) = &mut self.latest else {
            return;
        };
        self.handle.refresh(snapshot);
        let snapshot = *snapshot;
        self.next_log = now + LOG_INTERVAL;
        for (index, estimate) in snapshot.estimates.into_iter().enumerate() {
            if let Some(estimate) = estimate {
                log::info!(
                    target: "motion-tracker::fusion",
                    "IMU {} {:?}, fresh_at_update={}, usable={}, tilt={}, yaw={}, gaps={}, rejected IMU/GNSS={}/{}, issue={:?}",
                    index + 1,
                    estimate.state,
                    snapshot.fresh[index],
                    estimate.navigation_usable,
                    estimate.tilt_ready,
                    estimate.yaw_ready,
                    estimate.imu_discontinuities,
                    estimate.rejected_imu,
                    estimate.rejected_gnss,
                    estimate.issue,
                );
            }
        }
        match (
            snapshot.selected_imu,
            snapshot.selected().and_then(|state| state.solution),
        ) {
            (Some(index), Some(solution)) => {
                let [north, east, down] = solution.velocity_ned_mps;
                log::info!(
                    target: "motion-tracker::fusion",
                    "selected IMU {}, t_us={}, lat={:.7}, lon={:.7}, ellipsoid_m={:.2}, NED_mps=[{:.3},{:.3},{:.3}], switches={}",
                    index + 1,
                    solution.timestamp_us,
                    FixedDecimal(solution.latitude_deg),
                    FixedDecimal(solution.longitude_deg),
                    FixedDecimal(solution.altitude_m),
                    FixedDecimal(f64::from(north)),
                    FixedDecimal(f64::from(east)),
                    FixedDecimal(f64::from(down)),
                    snapshot.selection_changes,
                );
            }
            _ => log::info!(
                target: "motion-tracker::fusion",
                "navigation unavailable, switches={}", snapshot.selection_changes,
            ),
        }
    }

    pub(super) fn fail_source(&self, fault: SensorFault) {
        fail(&self.inputs, fault);
    }

    pub(super) fn stop(self: Box<Self>) -> io::Result<FusionStats> {
        self.handle.stop()
    }
}

/// The same raw sample continues to publication/export before this submission.
/// The fusion owner retains overflow and terminal state independently.
pub(super) fn submit(inputs: &FusionInputs, measurement: Measurement) -> Submit {
    match measurement {
        Measurement::Imu(0, sample) => inputs.imu.submit(sample),
        Measurement::Imu(1, sample) => inputs.secondary_imu.submit(sample),
        Measurement::Imu(_, _) => Submit::Disabled,
        Measurement::Gnss(fix) => inputs.gnss.submit(fix),
    }
}

pub(super) fn fail(inputs: &FusionInputs, fault: SensorFault) {
    match fault {
        SensorFault::Imu(0, _) => inputs.imu.fail(),
        SensorFault::Imu(1, _) => inputs.secondary_imu.fail(),
        SensorFault::Imu(_, _) => {}
        SensorFault::Gnss(_) => inputs.gnss.fail(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dual_mode_requires_a_configured_second_sensor() {
        assert!(Mode::Primary.config(false).unwrap().secondary.is_none());
        assert!(Mode::Primary.config(true).unwrap().secondary.is_none());
        assert!(Mode::Dual.config(true).unwrap().secondary.is_some());
        assert_eq!(
            Mode::Dual.config(false).unwrap_err().kind(),
            io::ErrorKind::Unsupported,
        );
    }

    #[test]
    fn measurement_routing_preserves_both_independent_imu_streams() {
        let config = FusionConfig {
            publish_every_imu: 1,
            ..Mode::Dual.config(true).unwrap()
        };
        let (service, inputs) = FusionService::with_config(config);
        let sample = imu::ImuSample {
            sequence: 11,
            timestamp_us: 10_000,
            is_capture_time: true,
            sample_interval_us: 10_000,
            accel_mps2: [0.0, 0.0, -9.80665],
            gyro_rps: [0.0; 3],
        };
        assert_eq!(
            submit(&inputs, Measurement::Imu(0, sample)),
            Submit::Accepted
        );
        assert_eq!(
            submit(
                &inputs,
                Measurement::Imu(
                    1,
                    imu::ImuSample {
                        sequence: 23,
                        ..sample
                    }
                )
            ),
            Submit::Accepted,
        );
        assert_eq!(
            submit(&inputs, Measurement::Imu(2, sample)),
            Submit::Disabled
        );
        let handle = service.start().unwrap();
        let first = handle.recv_timeout(Duration::from_secs(1)).unwrap();
        let second = handle.recv_timeout(Duration::from_secs(1)).unwrap();
        assert_eq!(first.estimates[0].unwrap().imu_sequence, 11);
        assert_eq!(second.estimates[0].unwrap().imu_sequence, 11);
        assert_eq!(second.estimates[1].unwrap().imu_sequence, 23);
        let stats = handle.stop().unwrap();
        assert_eq!(stats.inputs, 2);
    }

    #[test]
    fn primary_mode_does_not_feed_secondary_samples_to_the_primary_filter() {
        let (_service, inputs) = FusionService::with_config(Mode::Primary.config(true).unwrap());
        let sample = imu::ImuSample {
            sequence: 1,
            timestamp_us: 10_000,
            is_capture_time: true,
            sample_interval_us: 10_000,
            accel_mps2: [0.0, 0.0, -9.80665],
            gyro_rps: [0.0; 3],
        };
        assert_eq!(
            submit(&inputs, Measurement::Imu(1, sample)),
            Submit::Disabled
        );
        assert_eq!(
            submit(&inputs, Measurement::Imu(0, sample)),
            Submit::Accepted
        );
    }

    #[test]
    fn owner_reported_failure_retires_only_its_imu_without_a_sensor_callback() {
        let (fusion, inputs) = Fusion::start(Mode::Dual, true, || {}).unwrap();
        // An acquisition can fail during join without delivering Failed. The
        // app owner's reaping path must still retire the affected estimator.
        fusion.fail_source(SensorFault::Imu(1, imu::DeviceError::Io));
        let snapshot = fusion.handle.recv_timeout(Duration::from_secs(1)).unwrap();
        let secondary = snapshot.estimates[1].unwrap();
        assert_eq!(
            secondary.issue,
            Some(navigation::EstimatorIssue::SourceFailed)
        );
        assert!(!secondary.navigation_usable);
        assert!(!snapshot.fresh[1]);
        assert_eq!(snapshot.estimates[0].unwrap().issue, None);

        let sample = imu::ImuSample {
            sequence: 1,
            timestamp_us: 10_000,
            is_capture_time: true,
            sample_interval_us: 10_000,
            accel_mps2: [0.0, 0.0, -9.80665],
            gyro_rps: [0.0; 3],
        };
        assert_eq!(inputs.secondary_imu.submit(sample), Submit::Disconnected);
        assert_eq!(inputs.imu.submit(sample), Submit::Accepted);
        assert_eq!(fusion.stop().unwrap().inputs, 1);
    }
}
