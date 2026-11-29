//! Optional BLE export measurements. Ordinary builds retain no counter storage.

#[cfg(feature = "probe")]
mod selected {
    use std::time::{Duration, Instant};

    #[derive(Clone, Copy, Default, PartialEq)]
    pub struct HighWater(usize);

    impl HighWater {
        pub fn record(&mut self, depth: usize) {
            self.0 = self.0.max(depth);
        }
    }

    #[derive(Default)]
    pub struct ExportTiming {
        last: Option<Instant>,
        max_gap: Duration,
    }

    impl ExportTiming {
        pub fn start(&mut self, now: Instant) {
            self.last = Some(now);
            self.max_gap = Duration::ZERO;
        }

        pub fn service(&mut self, now: Instant) {
            if let Some(last) = self.last.as_mut() {
                self.max_gap = self.max_gap.max(now.duration_since(*last));
                *last = now;
            }
        }

        pub fn finish(&mut self, high_water: HighWater) {
            if self.last.take().is_some() {
                let high_water = high_water.0;
                log::info!(
                    target: "nxrs_motion_tracker::communications::radio",
                    "motion-tracker BLE export: high_water={high_water} samples max_service_gap={} us",
                    self.max_gap.as_micros(),
                );
            }
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn counters_track_peaks_and_restart_for_each_export() {
            let mut high_water = HighWater::default();
            for depth in [2, 5, 1] {
                high_water.record(depth);
            }
            assert_eq!(high_water.0, 5);
            let now = Instant::now();
            let mut timing = ExportTiming::default();
            timing.service(now);
            assert_eq!(timing.last, None);
            timing.start(now);
            timing.service(now + Duration::from_millis(3));
            timing.service(now + Duration::from_millis(8));
            timing.service(now + Duration::from_millis(9));
            assert_eq!(timing.max_gap, Duration::from_millis(5));
            timing.finish(high_water);
            assert_eq!(timing.last, None);
            timing.service(now + Duration::from_secs(1));
            assert_eq!(timing.max_gap, Duration::from_millis(5));
            timing.start(now + Duration::from_secs(2));
            assert_eq!(timing.max_gap, Duration::ZERO);
            high_water = HighWater::default();
            high_water.record(1);
            assert_eq!(high_water.0, 1);
        }
    }
}

#[cfg(not(feature = "probe"))]
mod selected {
    use std::time::Instant;

    #[derive(Clone, Copy, Default, PartialEq)]
    pub struct HighWater {}

    impl HighWater {
        pub fn record(&mut self, _: usize) {}
    }

    #[derive(Default)]
    pub struct ExportTiming {}

    impl ExportTiming {
        pub fn start(&mut self, _: Instant) {}
        pub fn service(&mut self, _: Instant) {}
        pub fn finish(&mut self, _: HighWater) {}
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn ordinary_build_retains_no_measurement_storage() {
            assert_eq!(std::mem::size_of::<HighWater>(), 0);
            assert_eq!(std::mem::size_of::<ExportTiming>(), 0);
        }
    }
}

pub(super) use selected::{ExportTiming, HighWater};
