use crate::tracker::{Reading, Snapshot};
use maps::{Position, Viewport, Zoom};
use std::{
    collections::VecDeque,
    time::{Duration, Instant},
};

pub const WINDOW: Duration = Duration::from_secs(12);
pub const SAMPLE_INTERVAL: Duration = Duration::from_millis(200);
pub(super) const MOTION_POINTS: usize = 61;
pub const ROUTE_POINTS: usize = 96;
const EARTH_RADIUS_M: f64 = 6_378_137.0;

#[derive(Default, Clone, Copy, Debug, Eq, PartialEq)]
pub enum Metric {
    #[default]
    Acceleration,
    Rotation,
}

#[derive(Clone, Copy)]
struct MotionSample {
    acceleration: [f32; 3],
    rotation: [f32; 3],
}

impl From<imu::ImuSample> for MotionSample {
    fn from(sample: imu::ImuSample) -> Self {
        Self {
            acceleration: sample.accel_mps2,
            rotation: sample.gyro_rps,
        }
    }
}

impl Metric {
    pub fn read(self, sample: imu::ImuSample) -> [f32; 3] {
        self.channels(sample.into())
    }

    fn channels(self, sample: MotionSample) -> [f32; 3] {
        match self {
            Self::Acceleration => sample.acceleration,
            Self::Rotation => sample.rotation,
        }
    }

    pub fn step(self) -> f32 {
        match self {
            Self::Acceleration => 10.0,
            Self::Rotation => 1.0,
        }
    }
}

struct Fix {
    latitude: f64,
    longitude: f64,
    map: Option<Position>,
    joins_previous: bool,
}

#[derive(Clone, Copy, Default)]
pub struct RoutePoint {
    pub east: f32,
    pub north: f32,
    pub joins_previous: bool,
}

pub struct History {
    motion: ui::History<[Option<MotionSample>; 2], MOTION_POINTS>,
    fixes: VecDeque<Fix>,
    fix_sequence: Option<u64>,
    last_fix: Option<Instant>,
    zoom: Zoom,
}

impl History {
    pub fn new(zoom: Zoom) -> Self {
        Self {
            motion: ui::History::new(),
            fixes: VecDeque::with_capacity(ROUTE_POINTS),
            fix_sequence: None,
            last_fix: None,
            zoom,
        }
    }

    pub fn record(&mut self, snapshot: &Snapshot, now: Instant) {
        self.motion.record(
            now,
            snapshot.imu.map(|reading| match reading {
                Reading::Live(sample) => Some(sample.into()),
                _ => None,
            }),
        );
        let Reading::Live(fix) = snapshot.gnss else {
            self.last_fix = None;
            return;
        };
        if self.fix_sequence == Some(fix.sequence) {
            return;
        }
        if self.fixes.len() == ROUTE_POINTS {
            self.fixes.pop_front();
        }
        self.fixes.push_back(Fix {
            latitude: fix.latitude_deg,
            longitude: fix.longitude_deg,
            map: Position::project(fix.latitude_deg, fix.longitude_deg, self.zoom),
            joins_previous: self
                .last_fix
                .is_some_and(|last| now.duration_since(last) < Duration::from_secs(4)),
        });
        self.fix_sequence = Some(fix.sequence);
        self.last_fix = Some(now);
    }

    pub fn motion(
        &self,
        imu: usize,
        metric: Metric,
        now: Instant,
    ) -> impl Iterator<Item = (f32, Option<[f32; 3]>)> + '_ {
        self.motion
            .window(now, WINDOW)
            .map(move |(fraction, sensors)| {
                (fraction, sensors[imu].map(|sample| metric.channels(sample)))
            })
    }

    pub fn project_viewport(
        &self,
        viewport: Viewport,
        points: &mut [RoutePoint; ROUTE_POINTS],
    ) -> usize {
        let mut count = 0;
        let mut joined = false;
        for fix in &self.fixes {
            let Some([east, north]) = fix.map.and_then(|point| viewport.project(point)) else {
                joined = false;
                continue;
            };
            points[count] = RoutePoint {
                east,
                north,
                joins_previous: joined && fix.joins_previous,
            };
            count += 1;
            joined = true;
        }
        count
    }

    pub fn project_route(&self, points: &mut [RoutePoint; ROUTE_POINTS]) -> usize {
        let (lat, lon) = self
            .fixes
            .front()
            .map_or((0.0, 0.0), |fi| (fi.latitude, fi.longitude));
        let parallel_radius = EARTH_RADIUS_M * lat.to_radians().cos();
        for (point, fix) in points.iter_mut().zip(&self.fixes) {
            *point = RoutePoint {
                east: (((fix.longitude - lon + 180.0).rem_euclid(360.0) - 180.0).to_radians()
                    * parallel_radius) as f32,
                north: ((fix.latitude - lat).to_radians() * EARTH_RADIUS_M) as f32,
                joins_previous: fix.joins_previous,
            };
        }
        self.fixes.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn motion_history_retains_both_metrics_and_sensor_gaps() {
        let now = Instant::now();
        let mut history = History::new(Zoom::default());
        let sample = imu::ImuSample {
            sequence: 1,
            timestamp_us: 42,
            sample_interval_us: 10_000,
            is_capture_time: true,
            accel_mps2: [1.0, 2.0, 3.0],
            gyro_rps: [4.0, 5.0, 6.0],
        };
        let mut snapshot = Snapshot {
            clock: None,
            imu: [Reading::Live(sample), Reading::Stale],
            gnss: Reading::Waiting,
        };
        history.record(&snapshot, now);
        snapshot.imu.swap(0, 1);
        history.record(&snapshot, now + WINDOW);
        assert!(history
            .motion(0, Metric::Acceleration, now + WINDOW)
            .eq([(0.0, Some(sample.accel_mps2)), (1.0, None),]));
        assert!(history
            .motion(1, Metric::Rotation, now + WINDOW)
            .eq([(0.0, None), (1.0, Some(sample.gyro_rps)),]));
    }

    #[test]
    fn route_ignores_duplicate_fixes_and_breaks_after_loss() {
        let now = Instant::now();
        let mut history = History::new(Zoom::default());
        let fix = |sequence, longitude_deg| {
            Reading::Live(gnss::GnssFix {
                sequence,
                timestamp_us: 0,
                is_capture_time: false,
                receiver_utc_ms: None,
                latitude_deg: 0.0,
                longitude_deg,
                altitude_m: None,
                velocity_ned_mps: None,
                speed_mps: 0.0,
                course_rad: None,
                quality: None,
            })
        };
        let mut snapshot = Snapshot {
            clock: None,
            imu: [Reading::Waiting; 2],
            gnss: fix(1, 179.9999),
        };
        history.record(&snapshot, now);
        history.record(&snapshot, now + SAMPLE_INTERVAL);
        snapshot.gnss = fix(2, -179.9999);
        history.record(&snapshot, now + Duration::from_secs(1));
        snapshot.gnss = Reading::Stale;
        history.record(&snapshot, now + Duration::from_secs(4));
        snapshot.gnss = fix(3, -179.9998);
        history.record(&snapshot, now + Duration::from_secs(5));
        let mut points = [RoutePoint::default(); ROUTE_POINTS];
        assert_eq!(history.project_route(&mut points), 3);
        assert!((22.0..23.0).contains(&points[1].east));
        assert!(points[1].joins_previous);
        assert!(!points[2].joins_previous);
    }
}
