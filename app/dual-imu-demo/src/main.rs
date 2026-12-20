//! Multi-instance proof using two independent service-owned IMU resources.
//!
//! The app selects logical devices through the portable device catalogue. Each service
//! acquires its selected device independently at start_on().
#![forbid(unsafe_code)]

use std::time::{Duration, Instant};
use std::{io, thread};

use imu_service::ImuService;
use messaging::control::Control;
use navigation::{FusionConfig, FusionHandle, FusionService, NavState};

fn first_state(fusion: &mut FusionHandle, name: &str) -> io::Result<NavState> {
    let deadline = Instant::now() + Duration::from_secs(1);
    loop {
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return Err(io::Error::new(
                io::ErrorKind::TimedOut,
                format!("{name} did not process an IMU sample"),
            ));
        }
        if let Some(snapshot) = fusion.try_latest()? {
            let state = snapshot.estimates[0].expect("primary estimator");
            // Acquisition independence is established by the pause and resume checks.
            if state.imu_sequence != 0 || state.rejected_imu != 0 {
                return Ok(state);
            }
        }
        thread::park_timeout(remaining);
    }
}

fn wait_for_progress(
    imu: &Control,
    fusion: &mut FusionHandle,
    baseline: u64,
    name: &str,
) -> io::Result<u64> {
    let deadline = Instant::now() + Duration::from_secs(1);
    loop {
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return Err(io::Error::new(
                io::ErrorKind::TimedOut,
                format!("{name} did not make progress"),
            ));
        }

        fusion.try_latest()?;

        let status = imu.status()?;
        if status.stats.produced > baseline {
            return Ok(status.stats.produced);
        }
        thread::park_timeout(remaining.min(Duration::from_millis(50)));
    }
}

fn run() -> Result<(), Box<dyn std::error::Error>> {
    let fusion_config = FusionConfig {
        inbox_capacity: 8,
        publish_every_imu: 1,
        ..FusionConfig::default()
    };

    let (fusion_a, inputs_a) = FusionService::with_config(fusion_config);
    let (fusion_b, inputs_b) = FusionService::with_config(fusion_config);

    let imu_a = ImuService::new();
    let imu_b = ImuService::new();

    let caller = thread::current();
    let wake = move || caller.unpark();
    let mut fusion_a = fusion_a.start_with_wake(wake.clone())?;
    let mut fusion_b = fusion_b.start_with_wake(wake)?;
    let (mut handle_a, imu_a) = imu_a
        .start_controlled_on(
            device::imu::primary_imu(),
            move |event| inputs_a.imu.accept(event),
            || {},
        )
        .map_err(|error| io::Error::other(format!("IMU A: {error:?}")))?;
    let (mut handle_b, imu_b) = imu_b
        .start_controlled_on(
            device::imu::secondary(),
            move |event| inputs_b.imu.accept(event),
            || {},
        )
        .map_err(|error| io::Error::other(format!("IMU B: {error:?}")))?;

    println!("DUAL_IMU topology:");
    println!("  app owns two independent FusionService instances");
    println!("  app owns two independent ImuService instances");
    println!("  each ImuService acquires a distinct named IMU device at start_on()");
    println!("  portable device references hide provider, bus and chip details");

    let first_a = first_state(&mut fusion_a, "pipeline A")?;
    let first_b = first_state(&mut fusion_b, "pipeline B")?;

    imu_a.pause()?;
    let paused_a = imu_a.status()?;
    let b_before = imu_b.status()?;
    if paused_a.sampling || !b_before.sampling {
        return Err("pause leaked across IMU service instances".into());
    }

    let b_after = wait_for_progress(&imu_b, &mut fusion_b, b_before.stats.produced, "pipeline B")?;
    let still_paused_a = imu_a.status()?;
    if still_paused_a.stats.produced != paused_a.stats.produced {
        return Err("paused IMU instance continued producing".into());
    }

    imu_a.resume()?;
    let resumed_a = wait_for_progress(
        &imu_a,
        &mut fusion_a,
        still_paused_a.stats.produced,
        "pipeline A",
    )?;

    handle_a
        .stop()
        .map_err(|error| io::Error::other(format!("IMU A stop: {error:?}")))?;
    handle_b
        .stop()
        .map_err(|error| io::Error::other(format!("IMU B stop: {error:?}")))?;
    let stats_a = imu_a.status()?.stats;
    let stats_b = imu_b.status()?.stats;
    let fusion_stats_a = fusion_a.stop()?;
    let fusion_stats_b = fusion_b.stop()?;

    if stats_a.produced == 0
        || stats_b.produced == 0
        || fusion_stats_a.inputs == 0
        || fusion_stats_b.inputs == 0
    {
        return Err("multi-instance proof did not exercise both pipelines".into());
    }

    println!(
        "DUAL_IMU PASS first_accepted=({},{}) rejected=({},{}) paused_a={} b_progress={}->{} resumed_a={} final=({},{})",
        first_a.imu_sequence,
        first_b.imu_sequence,
        first_a.rejected_imu,
        first_b.rejected_imu,
        paused_a.stats.produced,
        b_before.stats.produced,
        b_after,
        resumed_a,
        stats_a.produced,
        stats_b.produced,
    );
    Ok(())
}

fn main() -> std::process::ExitCode {
    match run() {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("dual-imu-demo: {error}");
            std::process::ExitCode::FAILURE
        }
    }
}
