//! Optional replay of an independently recorded, synchronized PPG-DaLiA subject.
use health_service::{Health, PulseInput};
use std::{
    env,
    fs::File,
    io::{BufRead, BufReader},
};

#[derive(Clone, Copy, Default)]
struct Metrics {
    windows: u32,
    available: u32,
    absolute_error: f64,
}

impl Metrics {
    fn observe(&mut self, reference: f64, estimate: Option<u16>) {
        self.windows += 1;
        if let Some(bpm) = estimate {
            self.available += 1;
            self.absolute_error += (f64::from(bpm) - reference).abs();
        }
    }

    fn report(self, activity: &str) {
        if self.windows == 0 {
            return;
        }
        let coverage = 100.0 * f64::from(self.available) / f64::from(self.windows);
        if self.available == 0 {
            println!(
                "{activity},{},{},{coverage:.2},unavailable",
                self.windows, self.available
            );
        } else {
            let mae = self.absolute_error / f64::from(self.available);
            println!(
                "{activity},{},{},{coverage:.2},{mae:.2}",
                self.windows, self.available
            );
        }
    }
}

#[test]
#[ignore = "requires externally supplied PPG-DaLiA replay"]
fn replay_subject() {
    let input = env::var_os("NXRS_PPG_REPLAY").expect("set NXRS_PPG_REPLAY to the extracted CSV");
    let reader = BufReader::new(File::open(input).unwrap());
    let mut lines = reader.lines();
    assert_eq!(
        lines.next().unwrap().unwrap(),
        "sequence,bvp,ax,ay,az,activity,reference_bpm"
    );
    let mut health = Health::default();
    let mut total = Metrics::default();
    let mut activities = [Metrics::default(); 9];
    let mut count = 0;
    for (i, line) in lines.enumerate() {
        let line = line.unwrap();
        let mut columns = line.split(',');
        let fields: [&str; 7] = std::array::from_fn(|_| columns.next().unwrap());
        assert!(columns.next().is_none());
        let sequence: u64 = fields[0].parse().unwrap();
        assert_eq!(sequence, i as u64);
        let timestamp_us = sequence * 15_625;
        if sequence.is_multiple_of(2) {
            let acceleration =
                [fields[2], fields[3], fields[4]].map(|value| value.parse().unwrap());
            health.imu(imu::ImuSample {
                sequence: sequence / 2,
                timestamp_us,
                is_capture_time: true,
                sample_interval_us: 31_250,
                accel_mps2: acceleration,
                gyro_rps: [f32::NAN; 3],
            });
        } else {
            assert!(fields[2..5].iter().all(|value| value.is_empty()));
        }
        let value: f32 = fields[1].parse().unwrap();
        let estimate = health
            .pulse(PulseInput {
                sequence,
                timestamp_us,
                sample_interval_us: 15_625,
                value: value.is_finite().then_some(value),
            })
            .value
            .ok();
        if sequence >= 511 && (sequence - 511).is_multiple_of(128) {
            let category: usize = fields[5].parse().unwrap();
            let reference: f64 = fields[6].parse().unwrap();
            assert!(reference.is_finite() && reference > 0.0);
            total.observe(reference, estimate);
            activities[category].observe(reference, estimate);
        } else {
            assert!(fields[5].is_empty() && fields[6].is_empty());
        }
        count += 1;
    }
    assert!(count >= 512);
    assert_eq!(total.windows as usize, (count - 512) / 128 + 1);
    println!("activity,windows,available,coverage_pct,mae_bpm");
    total.report("all");
    for (name, metrics) in [
        "transition/mixed",
        "sitting",
        "stairs",
        "table soccer",
        "cycling",
        "driving",
        "lunch",
        "walking",
        "working",
    ]
    .into_iter()
    .zip(activities)
    {
        metrics.report(name);
    }
}
