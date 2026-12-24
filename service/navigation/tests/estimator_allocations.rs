//! Isolated public-API check of Rust allocator calls during estimator lifetime.
//! This measures the host Rust global allocator, not native allocation, task
//! stacks, execution time, or physical sensor behavior. No estimator warmup
//! precedes the measured construction and first initialization.
#![forbid(unsafe_code)]

use gnss::GnssFix;
use imu::ImuSample;
use navigation::{Estimator, EstimatorIssue, FusionSnapshot};
use nxrs_allocation_probe::{begin_measurement, Tracking};
use sensor_fusion::navigation::geodetic::{self, Ned, Sensor, EARTH_RATE};
use sensor_fusion::navigation::prediction;
use sensor_fusion::{Config, MountMode, RuntimeError, SensorFusion};
use stack_algebra::robotics::Rotation;
use std::alloc::System;
use std::hint::black_box;
use std::mem::size_of;

#[global_allocator]
static ALLOCATOR: Tracking<System> = Tracking::new(System);

#[derive(Clone, Copy)]
struct QuietInput {
    acceleration: [f32; 3],
    angular_rate: [f32; 3],
}

impl QuietInput {
    fn new() -> Self {
        let position = geodetic::geodetic_to_ecef(0.0, 0.0, 123.0).unwrap();
        let q_se = (geodetic::ned_to_ecef(0.0, 0.0).unwrap() * Rotation::<Ned, Sensor>::identity())
            .inverse();
        Self {
            acceleration: (q_se * -prediction::gravity(position).0).into_array(),
            angular_rate: (q_se * EARTH_RATE).into_array(),
        }
    }

    fn sample(self, sequence: u64, timestamp_us: u64) -> ImuSample {
        ImuSample {
            sequence,
            timestamp_us,
            is_capture_time: true,
            sample_interval_us: 10_000,
            accel_mps2: self.acceleration,
            gyro_rps: self.angular_rate,
        }
    }
}

fn config() -> Config {
    let mut config = Config::default();
    // Known mounting and steady forward motion exercise the navigation loop.
    config.initialization.mount_mode = MountMode::Manual(Rotation::identity());
    config.initialization.prior_std.as_mut_slice()[15..18].fill(0.02);
    config.timing.buffer_latency_s = 0.0;
    config.constraints.rear_axle = false;
    config.constraints.gyro_turn = false;
    config
}

fn fix(sequence: u64, timestamp_us: u64) -> GnssFix {
    GnssFix {
        sequence,
        timestamp_us,
        is_capture_time: true,
        receiver_utc_ms: None,
        latitude_deg: timestamp_us as f64 * 6.0e-6 / 110_574.0,
        longitude_deg: 0.0,
        altitude_m: Some(123.0),
        velocity_ned_mps: Some([6.0, 0.0, 0.0]),
        speed_mps: 6.0,
        course_rad: None,
        quality: Some(gnss::FixQuality {
            satellites_used: 12,
            horizontal_accuracy_m: 1.0,
            vertical_accuracy_m: 2.0,
            speed_accuracy_mps: 0.1,
            position_dop: None,
            satellites: None,
        }),
    }
}

#[derive(Clone, Copy)]
struct Updates {
    imu_after_solution: u64,
    gnss_after_solution: u64,
}

/// Initialize through public inputs, then exercise numerical updates after a
/// real solution exists. Each receiver epoch arrives within the firmware FIFO.
fn constant_velocity_run(estimator: &mut Estimator, input: QuietInput, start_us: u64) -> Updates {
    let mut updates = Updates {
        imu_after_solution: 0,
        gnss_after_solution: 0,
    };
    let mut first_epoch = None;
    for sequence in 0..=120 {
        let timestamp = start_us + sequence * 10_000;
        if sequence % 10 == 0 {
            assert!(estimator.on_gnss(fix(sequence / 10 + 1, timestamp)));
            if first_epoch.is_some() {
                updates.gnss_after_solution += 1;
            }
        }
        assert!(estimator.on_imu(input.sample(sequence, timestamp)));
        if first_epoch.is_some() {
            updates.imu_after_solution += 1;
        }
        if let Some(solution) = black_box(estimator.snapshot()).solution {
            first_epoch.get_or_insert(solution.timestamp_us);
        }
    }
    let final_state = black_box(estimator.snapshot());
    let solution = final_state.solution.expect("GNSS startup completed");
    assert!(final_state.navigation_usable);
    assert!(solution.timestamp_us > first_epoch.unwrap());
    assert!(updates.imu_after_solution >= 90);
    assert!(updates.gnss_after_solution >= 9);
    updates
}

fn exercise(input: QuietInput) -> Updates {
    let mut estimator = Estimator::new(config()).unwrap();
    let first = constant_velocity_run(&mut estimator, input, 0);
    let prior_solution = estimator.snapshot().solution;

    let mut malformed_fix = fix(14, 1_210_000);
    malformed_fix.altitude_m = None;
    assert!(!estimator.on_gnss(malformed_fix));
    assert_eq!(estimator.snapshot().solution, prior_solution);
    let mut oversized_fix = fix(14, 1_210_000);
    oversized_fix
        .quality
        .as_mut()
        .unwrap()
        .horizontal_accuracy_m = f32::MAX;
    assert!(estimator.on_gnss(oversized_fix));
    assert_eq!(estimator.snapshot().solution, prior_solution);
    assert_eq!(estimator.revision(), 0);

    // A finite but unrepresentable aperture exercises the actual numerical
    // error path after the latency queue reaches that physical interval.
    let mut numerical_failure = false;
    for sequence in 121..=129 {
        let mut sample = input.sample(sequence, sequence * 10_000);
        if sequence == 121 {
            sample.accel_mps2 = [f32::MAX; 3];
        }
        if !estimator.on_imu(sample) {
            assert!(matches!(
                estimator.snapshot().issue,
                Some(EstimatorIssue::Filter(RuntimeError::Filter(_)))
            ));
            numerical_failure = true;
            break;
        }
    }
    assert!(numerical_failure);
    assert_eq!(estimator.snapshot().rejected_gnss, 2);
    assert_eq!(estimator.snapshot().solution, None);
    let retired_revision = estimator.revision();

    let mut malformed_imu = input.sample(130, 1_300_000);
    malformed_imu.accel_mps2[0] = f32::NAN;
    assert!(!estimator.on_imu(malformed_imu));
    assert!(!estimator.on_imu(malformed_imu));
    assert_eq!(estimator.revision(), retired_revision);

    estimator.reset();
    let second = constant_velocity_run(&mut estimator, input, 2_000_000);
    let before_gap = estimator.revision();
    // Sample 121 is absent. The 20 ms gap is below the core's 100 ms maximum.
    assert!(estimator.on_imu(input.sample(122, 3_220_000)));
    assert_eq!(estimator.snapshot().solution, None);
    assert_ne!(estimator.revision(), before_gap);

    estimator.fail();
    assert!(!estimator.on_imu(input.sample(123, 3_230_000)));
    assert!(!estimator.on_gnss(fix(14, 3_230_000)));
    assert_eq!(
        estimator.snapshot().issue,
        Some(EstimatorIssue::SourceFailed)
    );
    estimator.reset();
    assert!(estimator.on_gnss(fix(1, 4_000_000)));
    for sequence in 0..=5 {
        assert!(estimator.on_imu(input.sample(sequence, 4_000_000 + sequence * 10_000)));
    }
    assert_eq!(
        black_box(estimator.snapshot())
            .solution
            .unwrap()
            .timestamp_us,
        4_000_000
    );
    black_box(estimator);

    Updates {
        imu_after_solution: first.imu_after_solution + second.imu_after_solution,
        gnss_after_solution: first.gnss_after_solution + second.gnss_after_solution,
    }
}

fn main() {
    begin_measurement();
    let input = QuietInput::new();
    let before = ALLOCATOR.snapshot();
    let updates = exercise(black_box(input));
    let after = ALLOCATOR.snapshot();
    after.no_allocator_calls_since(before).unwrap();
    after.report(before, "navigation", "estimator", "lifecycle");
    println!(
        "HOST_ESTIMATOR_UPDATES imu_after_solution={} gnss_after_solution={}",
        updates.imu_after_solution, updates.gnss_after_solution
    );
    println!(
        "HOST_TYPE_BYTES Estimator={} SensorFusion={} FusionSnapshot={} GnssFix={}",
        size_of::<Estimator>(),
        size_of::<SensorFusion>(),
        size_of::<FusionSnapshot>(),
        size_of::<GnssFix>()
    );

    // Confirm this executable's allocator detects a deliberate allocation.
    let before_control = ALLOCATOR.snapshot();
    let control = black_box(Box::new(black_box([7_u8; 32])));
    let after_control = ALLOCATOR.snapshot();
    assert!(after_control.alloc > before_control.alloc);
    assert!(after_control
        .no_allocator_calls_since(before_control)
        .is_err());
    drop(control);
}
