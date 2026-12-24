//! Navigation runs on one computation worker, independent of drawing.

use navigation::{
    EstimatorConfig, FusionConfig, FusionHandle, FusionInputs, FusionService, FusionStats,
    PositionReader, Solution,
};
use std::io;
use std::time::{Duration, Instant};
use text::FixedDecimal;

const LOG_INTERVAL: Duration = Duration::from_secs(1);

pub(super) struct Fusion {
    handle: FusionHandle,
    next_log: Instant,
}

impl Fusion {
    // Keep setup and the retained snapshot off the small display-task frame.
    #[inline(never)]
    pub(super) fn start(
        secondary_present: bool,
        publish_position: bool,
    ) -> io::Result<(Self, FusionInputs, Option<PositionReader>)> {
        let defaults = FusionConfig::default();
        let config = FusionConfig {
            secondary: secondary_present.then(EstimatorConfig::default),
            // Two 100 Hz lanes can produce coincident covariance and GNSS
            // updates. Reserve roughly 630 ms of input at setup; freshness
            // still invalidates estimates that lag the application's deadline.
            inbox_capacity: if secondary_present {
                128
            } else {
                defaults.inbox_capacity
            },
            // Each 100 Hz lane publishes at 10 Hz so the selected estimate
            // advances at that rate even when the two lanes finish together.
            fresh_for: crate::tracker::IMU_FRESH,
            ..defaults
        };
        let (mut service, inputs) = FusionService::with_config(config);
        let position = if publish_position {
            service.position_reader()
        } else {
            None
        };
        let handle = service.start()?;
        Ok((
            Self {
                handle,
                next_log: Instant::now(),
            },
            inputs,
            position,
        ))
    }

    #[inline(never)]
    pub(super) fn solution(&mut self) -> io::Result<Option<(usize, Solution)>> {
        Ok(self
            .handle
            .latest()?
            .and_then(|snapshot| Some((snapshot.selected_imu?, snapshot.selected()?.solution?))))
    }

    /// Navigation records use the existing RAM log. Limit their rate because
    /// the relay drains at most 96 bytes per 100 ms alongside other diagnostics.
    #[inline(never)]
    pub(super) fn report(&mut self, now: Instant) -> io::Result<()> {
        if now < self.next_log {
            return Ok(());
        }
        let Some(snapshot) = self.handle.latest()? else {
            return Ok(());
        };
        self.next_log = now + LOG_INTERVAL;
        for (index, estimate) in snapshot.estimates.into_iter().enumerate() {
            if let Some(estimate) = estimate {
                log::info!(
                    target: "motion-tracker::fusion",
                    "IMU {} {:?}, fresh={}, usable={}, tilt={}, yaw={}, t_us={:?}, seq={}/{}, gaps={}, rejected={}/{}, issue={:?}",
                    index + 1,
                    estimate.state,
                    snapshot.fresh[index],
                    estimate.navigation_usable,
                    estimate.tilt_ready,
                    estimate.yaw_ready,
                    estimate.solution.map(|solution| solution.timestamp_us),
                    estimate.imu_sequence,
                    estimate.gnss_sequence,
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
        Ok(())
    }

    pub(super) fn stop(self) -> io::Result<FusionStats> {
        let stats = self.handle.stop()?;
        log::info!(
            target: "motion-tracker::fusion",
            "stopped inputs={} outputs={} continuity_resets={}",
            stats.inputs, stats.outputs, stats.continuity_resets,
        );
        Ok(stats)
    }
}
