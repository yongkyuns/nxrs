//! Generated inputs have independent step and optical pulse timing references.
use health_service::{Health, PulseInput, Unavailable};
use nxrs_allocation_probe::{begin_measurement, Tracking};
use std::{alloc::System, hint::black_box};

#[global_allocator]
static ALLOCATOR: Tracking<System> = Tracking::new(System);

fn imu(sequence: u64, time: u64, period: u32, z: f32) -> imu::ImuSample {
    imu::ImuSample {
        sequence,
        timestamp_us: time,
        is_capture_time: true,
        sample_interval_us: period,
        accel_mps2: [0.0, 0.0, z],
        gyro_rps: [f32::NAN; 3], // Activity needs acceleration only.
    }
}

fn optical(sequence: u64, time: u64, period: u32, value: f32) -> PulseInput {
    PulseInput {
        sequence,
        timestamp_us: time,
        sample_interval_us: period,
        value: Some(value),
    }
}

fn steps(period: u32) {
    let mut health = Health::default();
    let mut last = None;
    for sequence in 0..10_000_000 / u64::from(period) {
        let time = sequence * u64::from(period);
        // Nineteen physical-input peaks at half-second intervals. A second
        // peak 120 ms later is within the detector's refractory window.
        let phase = time % 500_000;
        let active = time >= 500_000 && ((phase < 40_000) || (120_000..160_000).contains(&phase));
        last = Some(health.imu(imu(
            sequence,
            time,
            period,
            if active { 12.0 } else { 9.81 },
        )));
    }
    let activity = last.unwrap().value.unwrap();
    assert_eq!(activity.observed_steps, 19);
    assert_eq!(activity.gaps, 0);
}

fn pulse(imu_period: u32, ppg_period: u32, beat_period: u64, rate: u16) -> (Health, u64, u64, u64) {
    let mut health = Health::default();
    let mut next_imu = 0;
    let mut next_ppg = 0;
    let mut result = Err(Unavailable::WarmingUp);
    while next_ppg * u64::from(ppg_period) < 8_000_000 {
        let time = next_ppg * u64::from(ppg_period);
        while next_imu * u64::from(imu_period) <= time {
            health.imu(imu(
                next_imu,
                next_imu * u64::from(imu_period),
                imu_period,
                9.81,
            ));
            next_imu += 1;
        }
        // Triangle pulse train with exact ground-truth peak period and a DC
        // offset representative of raw optical counts, without sensor claims.
        let phase = (time % beat_period) as f32 / beat_period as f32;
        let amplitude = 1.0 - (2.0 * phase - 1.0).abs();
        result = health
            .pulse(optical(
                next_ppg,
                time,
                ppg_period,
                100_000.0 + 800.0 * amplitude,
            ))
            .value;
        next_ppg += 1;
    }
    assert!(result.unwrap().abs_diff(rate) <= 1);
    (health, next_imu, next_ppg, next_ppg * u64::from(ppg_period))
}

fn exercise() {
    steps(20_000);
    steps(40_000);
    // Reference sample rates plus PPG-DaLiA native 32/64 Hz input cadences.
    pulse(20_000, 20_000, 500_000, 120);
    pulse(40_000, 40_000, 1_000_000, 60);
    pulse(40_000, 40_009, 1_000_000, 60);
    let (mut health, imu_sequence, ppg_sequence, time) = pulse(31_250, 15_625, 1_000_000, 60);
    assert_eq!(health.latest(time).pulse_bpm.unwrap().value, Ok(60));
    let moving = health.imu(imu(imu_sequence, time, 31_250, 12.0));
    assert!(moving.value.unwrap().moving);
    assert_eq!(
        health.latest(time).pulse_bpm.unwrap().value,
        Err(Unavailable::Motion)
    );
    assert_eq!(
        health.pulse(optical(ppg_sequence, time, 15_625, 1.0)).value,
        Err(Unavailable::Motion)
    );
    assert_eq!(
        health
            .pulse(optical(ppg_sequence + 2, time + 31_250, 15_625, 1.0))
            .value,
        Err(Unavailable::Gap)
    );
    assert_eq!(
        health.latest(time + 1_000_000).activity.unwrap().value,
        Err(Unavailable::Stale)
    );

    health.imu_stopped(time + 1_000_000);
    health.pulse_stopped(time + 1_000_000);
    assert_eq!(
        health.latest(time + 1_000_000).pulse_bpm.unwrap().value,
        Err(Unavailable::Gap)
    );
    let restart = time + 2_000_000;
    health.imu(imu(0, restart, 20_000, 9.81));
    assert_eq!(
        health.pulse(optical(0, restart, 20_000, 1.0)).value,
        Err(Unavailable::WarmingUp)
    );
    let mut result = Err(Unavailable::WarmingUp);
    for sequence in 1..150 {
        let time = restart + sequence * 20_000;
        health.imu(imu(sequence, time, 20_000, 9.81));
        result = health.pulse(optical(sequence, time, 20_000, 1.0)).value;
    }
    assert_eq!(result, Err(Unavailable::NoSignal));
    let time = restart + 150 * 20_000;
    health.imu(imu(150, time, 20_000, 9.81));
    assert_eq!(
        health.pulse(optical(150, time, 20_000, f32::NAN)).value,
        Err(Unavailable::Invalid)
    );
    assert_eq!(
        health.imu(imu(151, time, 20_000, 12.0)).value,
        Err(Unavailable::Gap)
    );
    assert_eq!(health.skin_temperature(time, Some(31.5)).value, Ok(31.5));
    assert_eq!(
        health.skin_temperature(time - 1, Some(33.0)).value,
        Err(Unavailable::Gap)
    );
    assert_eq!(
        health.skin_temperature(time, Some(33.0)).value,
        Err(Unavailable::Gap)
    );
    assert_eq!(
        health.skin_temperature(time + 1, None).value,
        Err(Unavailable::Invalid)
    );
    assert_eq!(
        health
            .latest(time + 20_000_000)
            .skin_temperature_c
            .unwrap()
            .value,
        Err(Unavailable::Stale)
    );
    black_box(health);
}

fn main() {
    begin_measurement();
    let before = ALLOCATOR.snapshot();
    exercise();
    let after = ALLOCATOR.snapshot();
    after.no_allocator_calls_since(before).unwrap();
    after.report(before, "health", "generated-replay", "lifecycle");
    println!("HOST_HEALTH_BYTES {}", std::mem::size_of::<Health>());
    let before_control = ALLOCATOR.snapshot();
    let control = black_box(Box::new(black_box([1u8; 8])));
    assert!(ALLOCATOR
        .snapshot()
        .no_allocator_calls_since(before_control)
        .is_err());
    drop(control);
}
