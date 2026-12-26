//! Native playback device/session qualification, independent of profile selection.
//! Small in-memory recordings exercise clocks, delivery, fusion and joined reuse.
#![forbid(unsafe_code)]
#![allow(
    clippy::result_large_err,
    reason = "HAL delivery returns rejected fixed-size measurements without allocating."
)]

use acquisition::playback::Recording;
use gnss::{Device as _, Session as _};
use imu::{Device as _, Session as _};
use messaging::{DeliveryError, DeliveryResult, Rejected};
use navigation::{EstimatorConfig, FusionConfig, FusionService, Submit};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, SyncSender, TrySendError};
use std::time::{Duration, Instant};

type ImuDevice = imu::construction::playback::Instance;
type GnssDevice = gnss::construction::playback::Instance;

const PERIOD_US: u32 = 10_050;
const IMU_TIMES: [u32; 11] = [
    0, 10_050, 20_099, 30_149, 40_199, 50_248, 60_298, 70_347, 80_397, 90_447, 100_496,
];

fn binary(imu_times: &[u32], gnss_times: &[u32], duration: u32) -> Vec<u8> {
    let mut bytes = Vec::from(*b"NXRSPL01");
    bytes.extend(1_u16.to_le_bytes());
    bytes.extend(64_u16.to_le_bytes());
    for value in [
        0,
        imu_times.len() as u32,
        gnss_times.len() as u32,
        PERIOD_US,
        28,
        64,
        duration,
    ] {
        bytes.extend(value.to_le_bytes());
    }
    for value in [191_158_u64, 64, 64 + 28 * imu_times.len() as u64] {
        bytes.extend(value.to_le_bytes());
    }
    assert_eq!(bytes.len(), 64);
    for time in imu_times {
        bytes.extend(time.to_le_bytes());
        for value in [0.125_f32, -0.25, 0.5, 1.0, -2.0, 9.8125] {
            bytes.extend(value.to_le_bytes());
        }
    }
    for time in gnss_times {
        bytes.extend(time.to_le_bytes());
        for value in [43.4789936_f64, -79.6924746, 128.783] {
            bytes.extend(value.to_le_bytes());
        }
        for value in [3.0_f32, 4.0, -2.0, 2.0, 3.0, 4.0, 0.1, 0.2, 0.3] {
            bytes.extend(value.to_le_bytes());
        }
    }
    bytes
}

struct Devices {
    imu: &'static ImuDevice,
    secondary: Option<&'static ImuDevice>,
    gnss: &'static GnssDevice,
}

fn devices(bytes: Vec<u8>, imu_count: usize) -> Devices {
    // Device construction deliberately requires permanent catalogue objects.
    // Each test owns a separate small fixture; no production test hook is used.
    let recording = Box::leak(Box::new(Recording::new(
        Box::leak(bytes.into_boxed_slice()),
        imu_count,
    )));
    Devices {
        imu: Box::leak(Box::new(ImuDevice::new("playback-primary", recording, 0))),
        secondary: (imu_count == 2).then(|| {
            &*Box::leak(Box::new(ImuDevice::new(
                "playback-secondary",
                recording,
                1,
            )))
        }),
        gnss: Box::leak(Box::new(GnssDevice::new("playback-gnss", recording))),
    }
}

fn deliver<T>(sender: &SyncSender<T>, value: T) -> DeliveryResult<T> {
    sender.try_send(value).map_err(|error| match error {
        TrySendError::Full(value) => Rejected {
            value,
            error: DeliveryError::Full,
        },
        TrySendError::Disconnected(value) => Rejected {
            value,
            error: DeliveryError::Closed,
        },
    })
}

fn until_closed<T>(receiver: Receiver<T>) -> Vec<T> {
    let deadline = Instant::now() + Duration::from_secs(2);
    let mut events = Vec::new();
    loop {
        match receiver.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
            Ok(event) => events.push(event),
            Err(RecvTimeoutError::Disconnected) => return events,
            Err(RecvTimeoutError::Timeout) => panic!("playback did not retire its event sink"),
        }
    }
}

fn samples(events: Vec<imu::Event>) -> Vec<imu::ImuSample> {
    events
        .into_iter()
        .map(|event| match event {
            imu::Event::Sample(sample) => sample,
            imu::Event::Temperature(_) => panic!("unexpected temperature"),
            imu::Event::Failed(error) => panic!("unexpected IMU failure: {error:?}"),
        })
        .collect()
}

fn fixes(events: Vec<gnss::Event>) -> Vec<gnss::GnssFix> {
    events
        .into_iter()
        .map(|event| match event {
            gnss::Event::Fix(fix) => fix,
            other => panic!("unexpected GNSS event: {other:?}"),
        })
        .collect()
}

#[test]
fn two_devices_share_capture_epochs_and_feed_independent_filter_histories() {
    let devices = devices(binary(&IMU_TIMES, &[10_050, 90_447], 100_496), 2);
    let (imu_tx, imu_rx) = mpsc::sync_channel(32);
    let (mut primary, applied) = devices
        .imu
        .open(devices.imu.default_config().unwrap(), move |event| deliver(&imu_tx, event))
        .unwrap();
    assert_eq!(applied.delivery_interval_us, PERIOD_US);
    assert_eq!(applied.counts_scale, None);
    let (gnss_tx, gnss_rx) = mpsc::sync_channel(8);
    let mut receiver = devices
        .gnss
        .open(move |event| deliver(&gnss_tx, event))
        .unwrap();

    // The final configured IMU has not opened. Neither early device may emit.
    assert_eq!(
        devices.imu.open_default(|_| Ok(())).err(),
        Some(imu::DeviceError::Busy)
    );
    assert_eq!(
        devices.gnss.open(|_| Ok(())).err(),
        Some(gnss::DeviceError::Busy)
    );
    assert_eq!(
        imu_rx.recv_timeout(Duration::from_millis(5)),
        Err(RecvTimeoutError::Timeout)
    );
    assert_eq!(gnss_rx.try_recv(), Err(mpsc::TryRecvError::Empty));

    let (other_tx, other_rx) = mpsc::sync_channel(32);
    let mut secondary = devices
        .secondary
        .unwrap()
        .open_default(move |event| deliver(&other_tx, event))
        .unwrap();
    let primary_samples = samples(until_closed(imu_rx));
    let secondary_samples = samples(until_closed(other_rx));
    let receiver_fixes = fixes(until_closed(gnss_rx));
    assert_eq!(primary_samples.len(), IMU_TIMES.len());
    assert_eq!(primary_samples, secondary_samples);
    assert_eq!(
        receiver_fixes.len(),
        2,
        "GNSS gaps must not manufacture events"
    );
    let epoch = primary_samples[0].timestamp_us;
    for (index, (sample, offset)) in primary_samples.iter().zip(IMU_TIMES).enumerate() {
        assert_eq!(sample.sequence, index as u64 + 1);
        assert_eq!(sample.timestamp_us, epoch + u64::from(offset));
        assert!(sample.is_capture_time);
        assert_eq!(sample.sample_interval_us, PERIOD_US);
        assert_eq!(sample.gyro_rps, [0.125, -0.25, 0.5]);
        assert_eq!(sample.accel_mps2, [1.0, -2.0, 9.8125]);
    }
    for (index, (fix, offset)) in receiver_fixes.iter().zip([10_050_u64, 90_447]).enumerate() {
        assert_eq!(fix.sequence, index as u64 + 1);
        assert_eq!(fix.timestamp_us, epoch + offset);
        assert!(fix.is_capture_time);
        assert_eq!(
            (fix.latitude_deg, fix.longitude_deg),
            (43.4789936, -79.6924746)
        );
        assert_eq!(fix.altitude_m, Some(128.783));
        assert_eq!(fix.velocity_ned_mps, Some([3.0, 4.0, -2.0]));
        assert_eq!(fix.speed_mps, 5.0);
        assert_eq!((fix.course_rad, fix.receiver_utc_ms), (None, None));
        let quality = fix.quality.unwrap();
        assert_eq!(quality.horizontal_accuracy_m, 3.0);
        assert_eq!(quality.vertical_accuracy_m, 4.0);
        assert_eq!(quality.speed_accuracy_mps, 0.3);
        assert_eq!(quality.satellites_used, 0);
        assert_eq!(quality.position_dop, None);
        assert_eq!(quality.satellites, None);
    }
    assert_eq!(
        (primary.dropped(), secondary.dropped(), receiver.dropped()),
        (0, 0, 0)
    );
    primary.join().unwrap();
    secondary.join().unwrap();
    receiver.join().unwrap();

    // The real playback workers above establish capture epochs, delivery and
    // retirement. Feed their captured observations in timestamp order for this
    // short fusion contract. Host scheduling can delay a GNSS callback beyond
    // the estimator's intentional five-IMU holdback; that late-input policy is
    // qualified separately, and should not make this normal-admission test flaky.
    let (service, inputs) = FusionService::with_config(FusionConfig {
        secondary: Some(EstimatorConfig::default()),
        publish_every_imu: 1,
        fresh_for: Duration::from_secs(1),
        ..FusionConfig::default()
    });
    let caller = std::thread::current();
    let mut fusion = service.start_with_wake(move || caller.unpark()).unwrap();
    let mut pending = receiver_fixes.iter().copied().peekable();
    for (primary, secondary) in primary_samples.iter().zip(&secondary_samples) {
        while let Some(fix) = pending.next_if(|fix| fix.timestamp_us <= primary.timestamp_us) {
            assert_eq!(inputs.gnss.submit(fix), Submit::Accepted);
        }
        assert_eq!(inputs.imu.submit(*primary), Submit::Accepted);
        assert_eq!(inputs.secondary_imu.submit(*secondary), Submit::Accepted);
    }
    assert!(pending.next().is_none());

    let deadline = Instant::now() + Duration::from_secs(2);
    let final_snapshot = loop {
        if let Some(snapshot) = fusion.try_latest().unwrap() {
            if snapshot.estimates.iter().all(|estimate| {
                estimate.is_some_and(|state| state.imu_sequence == 11 && state.gnss_sequence == 2)
            }) {
                break snapshot;
            }
        }
        let remaining = deadline.saturating_duration_since(Instant::now());
        assert!(
            !remaining.is_zero(),
            "both estimators must receive the complete recording"
        );
        std::thread::park_timeout(remaining);
    };
    for estimate in final_snapshot.estimates.into_iter().flatten() {
        assert_eq!(estimate.imu_discontinuities, 0);
        assert_eq!((estimate.rejected_imu, estimate.rejected_gnss), (0, 0));
    }
    // This short fixture qualifies admission, not gravity/mount initialization.
    assert_eq!(final_snapshot.selected_imu, None);
    let stats = fusion.stop().unwrap();
    assert_eq!(stats.inputs, 24);
    assert_eq!(stats.continuity_resets, 0);
}

struct NotifyDrop(SyncSender<()>);
impl Drop for NotifyDrop {
    fn drop(&mut self) {
        let _ = self.0.try_send(());
    }
}

#[test]
fn full_sinks_count_every_rejected_measurement_without_stalling_playback() {
    let devices = devices(binary(&IMU_TIMES, &[0, 80_397], 100_496), 1);
    let (done_tx, done_rx) = mpsc::sync_channel(2);
    let imu_guard = NotifyDrop(done_tx.clone());
    let mut primary = devices
        .imu
        .open_default(move |event| {
            let _retain = &imu_guard;
            Err(Rejected {
                value: event,
                error: DeliveryError::Full,
            })
        })
        .unwrap();
    let gnss_guard = NotifyDrop(done_tx);
    let mut receiver = devices
        .gnss
        .open(move |event| {
            let _retain = &gnss_guard;
            Err(Rejected {
                value: event,
                error: DeliveryError::Full,
            })
        })
        .unwrap();
    for _ in 0..2 {
        done_rx.recv_timeout(Duration::from_secs(1)).unwrap();
    }
    primary.join().unwrap();
    receiver.join().unwrap();
    assert_eq!(primary.dropped(), IMU_TIMES.len() as u32);
    assert_eq!(receiver.dropped(), 2);
}

#[test]
fn stopping_during_a_long_gnss_gap_wakes_and_joins_the_actual_session() {
    let devices = devices(binary(&IMU_TIMES, &[0, 3_000_000], 3_000_000), 1);
    let mut primary = devices.imu.open_default(|_| Ok(())).unwrap();
    let (tx, rx) = mpsc::sync_channel(4);
    let mut receiver = devices.gnss.open(move |event| deliver(&tx, event)).unwrap();
    assert!(matches!(
        rx.recv_timeout(Duration::from_secs(1)).unwrap(),
        gnss::Event::Fix(_)
    ));
    assert_eq!(
        rx.recv_timeout(Duration::from_millis(5)),
        Err(RecvTimeoutError::Timeout)
    );
    let before = Instant::now();
    receiver.request_stop().unwrap();
    receiver.join().unwrap();
    assert!(before.elapsed() < Duration::from_secs(1));
    // Retiring one source interrupts this shared recording generation. The
    // remaining session must also retire before a new recording can start.
    primary.request_stop().unwrap();
    let result = primary.join();
    assert!(matches!(result, Ok(()) | Err(imu::DeviceError::Io)));
}

#[test]
fn stopping_before_the_last_device_opens_releases_the_start_barrier() {
    let devices = devices(binary(&IMU_TIMES, &[0], 100_496), 2);
    let (tx, rx) = mpsc::sync_channel(2);
    let mut primary = devices
        .imu
        .open_default(move |event| deliver(&tx, event))
        .unwrap();
    assert_eq!(
        rx.recv_timeout(Duration::from_millis(5)),
        Err(RecvTimeoutError::Timeout)
    );
    let before = Instant::now();
    primary.request_stop().unwrap();
    primary.join().unwrap();
    assert!(before.elapsed() < Duration::from_secs(1));
    assert_eq!(rx.try_recv(), Err(mpsc::TryRecvError::Disconnected));
}

#[test]
fn early_gnss_eof_waits_for_common_end_and_completed_devices_can_reopen() {
    let devices = devices(binary(&IMU_TIMES, &[0], 100_496), 1);
    let mut previous_end = None;
    for _ in 0..2 {
        let (imu_tx, imu_rx) = mpsc::sync_channel(32);
        let mut primary = devices
            .imu
            .open_default(move |event| deliver(&imu_tx, event))
            .unwrap();
        let (gnss_tx, gnss_rx) = mpsc::sync_channel(4);
        let before_start = Instant::now();
        let mut receiver = devices
            .gnss
            .open(move |event| deliver(&gnss_tx, event))
            .unwrap();
        // Observe the GNSS sink first: the single early fix must not retire it.
        let receiver_fixes = fixes(until_closed(gnss_rx));
        assert!(before_start.elapsed() >= Duration::from_micros(100_496));
        let primary_samples = samples(until_closed(imu_rx));
        primary.join().unwrap();
        receiver.join().unwrap();
        assert_eq!((primary_samples.len(), receiver_fixes.len()), (11, 1));
        assert_eq!(primary_samples[0].sequence, 1);
        assert_eq!(receiver_fixes[0].sequence, 1);
        assert_eq!(
            receiver_fixes[0].timestamp_us,
            primary_samples[0].timestamp_us
        );
        if let Some(end) = previous_end {
            assert!(primary_samples[0].timestamp_us > end);
        }
        previous_end = Some(primary_samples.last().unwrap().timestamp_us);
    }
}

#[test]
fn malformed_imu_failure_survives_a_full_terminal_sink_and_repeated_join() {
    let mut bytes = binary(&IMU_TIMES, &[3_000_000], 3_000_000);
    bytes[64 + 28 + 4..64 + 28 + 8].copy_from_slice(&f32::NAN.to_le_bytes());
    let devices = devices(bytes, 1);
    let (failure_tx, failure_rx) = mpsc::sync_channel(1);
    let mut notified = false;
    let mut primary = devices
        .imu
        .open_default(move |event| {
            if let imu::Event::Failed(error) = event {
                if !notified {
                    failure_tx.try_send(error).unwrap();
                    notified = true;
                }
            }
            Err(Rejected {
                value: event,
                error: DeliveryError::Full,
            })
        })
        .unwrap();
    let (gnss_tx, gnss_rx) = mpsc::sync_channel(4);
    let mut receiver = devices
        .gnss
        .open(move |event| deliver(&gnss_tx, event))
        .unwrap();
    assert_eq!(
        failure_rx.recv_timeout(Duration::from_secs(1)).unwrap(),
        imu::DeviceError::InvalidData
    );
    assert_eq!(primary.dropped(), 1);
    primary.request_stop().unwrap();
    assert_eq!(primary.join(), Err(imu::DeviceError::InvalidData));
    assert_eq!(primary.join(), Err(imu::DeviceError::InvalidData));
    assert_eq!(
        gnss_rx.recv_timeout(Duration::from_secs(1)).unwrap(),
        gnss::Event::Failed(gnss::DeviceError::Io)
    );
    assert_eq!(receiver.join(), Err(gnss::DeviceError::Io));
}

#[test]
fn malformed_gnss_failure_is_retained_when_its_notification_is_closed() {
    let mut bytes = binary(&IMU_TIMES, &[0], 100_496);
    let quality = 64 + IMU_TIMES.len() * 28 + 40;
    bytes[quality..quality + 4].copy_from_slice(&0_f32.to_le_bytes());
    let devices = devices(bytes, 1);
    let (imu_tx, imu_rx) = mpsc::sync_channel(4);
    let mut primary = devices
        .imu
        .open_default(move |event| deliver(&imu_tx, event))
        .unwrap();
    let (failure_tx, failure_rx) = mpsc::sync_channel(1);
    let mut receiver = devices
        .gnss
        .open(move |event| {
            if let gnss::Event::Failed(error) = event {
                failure_tx.try_send(error).unwrap();
            }
            Err(Rejected {
                value: event,
                error: DeliveryError::Closed,
            })
        })
        .unwrap();
    assert_eq!(
        failure_rx.recv_timeout(Duration::from_secs(1)).unwrap(),
        gnss::DeviceError::InvalidData
    );
    assert_eq!(receiver.join(), Err(gnss::DeviceError::InvalidData));
    assert_eq!(receiver.join(), Err(gnss::DeviceError::InvalidData));
    assert_eq!(receiver.dropped(), 0);
    assert_eq!(
        imu_rx.recv_timeout(Duration::from_secs(1)).unwrap(),
        imu::Event::Failed(imu::DeviceError::Io)
    );
    assert_eq!(primary.join(), Err(imu::DeviceError::Io));
}

/// Full recorded numerical/codec regression. The ordinary device tests above
/// qualify real-time pacing; this deliberately does not wait 35 minutes or add
/// an accelerated mode to the production playback runtime.
#[test]
#[cfg(not(debug_assertions))]
#[ignore = "prepare the covered-parking binary, then run this host test with --release"]
fn full_recording_initializes_and_recovers_navigation_without_reference_inputs() {
    use navigation::Estimator;
    use std::path::{Path, PathBuf};

    let path = std::env::var_os("NXRS_TEST_PLAYBACK_DATASET")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../../target/playback/covered-parking-urban-drive-gnss-outage-001.bin")
        });
    assert_eq!(
        std::fs::metadata(&path)
            .expect("run tools/prepare-sensor-playback.py first")
            .len(),
        6_223_624,
        "this test requires the complete covered-parking fixture"
    );
    let bytes = Box::leak(std::fs::read(path).unwrap().into_boxed_slice());
    let recording = Recording::new(bytes, 2);
    let header = recording.header().unwrap();
    assert_eq!((header.imu_records, header.gnss_records), (213_790, 3_710));
    assert_eq!(header.imu_period_us, 10_050);
    assert_eq!(header.source_start_us, 191_158);
    assert_eq!(header.duration_us, 2_148_502_716);

    let started = Instant::now();
    let mut estimators: [Estimator; 2] =
        std::array::from_fn(|_| Estimator::new(EstimatorConfig::default()).unwrap());
    let (mut imu_index, mut gnss_index) = (0, 0);
    let mut imu_next = Some(recording.imu(0).unwrap());
    let mut gnss_next = Some(recording.gnss(0).unwrap());
    let mut next_observation_us = 0;
    let mut initialized_us = None;
    let mut first_ready_us = None;
    let mut recovered_ready_us = None;
    let (mut usable_before, mut usable_after) = (0, 0);
    let (mut gap_first_us, mut gap_last_us) = (None, None);
    let (mut gap_observations, mut gap_gnss_sequence) = (0, None);
    let (mut gap_usable, mut gap_tilt_ready, mut gap_yaw_ready) = (0, 0, 0);
    let mut previous_solution_us = None;
    while imu_next.is_some() || gnss_next.is_some() {
        // Preserve the upstream replay's IMU-first ordering for equal epochs.
        let choose_imu = match (imu_next, gnss_next) {
            (Some(imu), Some(gnss)) => imu.offset_us <= gnss.offset_us,
            (Some(_), None) => true,
            _ => false,
        };
        let input_epoch_us = if choose_imu {
            let record = imu_next.take().unwrap();
            let timestamp_us = header.source_start_us + u64::from(record.offset_us);
            let sample = imu::ImuSample {
                sequence: imu_index as u64 + 1,
                timestamp_us,
                is_capture_time: true,
                sample_interval_us: header.imu_period_us,
                accel_mps2: record.accel_mps2,
                gyro_rps: record.gyro_rps,
            };
            for estimator in &mut estimators {
                assert!(
                    estimator.on_imu(sample),
                    "IMU {} rejected at {timestamp_us}: {:?}",
                    sample.sequence,
                    estimator.snapshot().issue,
                );
            }
            imu_index += 1;
            imu_next = (imu_index < header.imu_records).then(|| recording.imu(imu_index).unwrap());
            timestamp_us
        } else {
            let record = gnss_next.take().unwrap();
            let timestamp_us = header.source_start_us + u64::from(record.offset_us);
            let [north, east, _] = record.velocity_ned_mps;
            let [pn, pe, pd] = record.position_std_m;
            let [vn, ve, vd] = record.velocity_std_mps;
            let fix = gnss::GnssFix {
                sequence: gnss_index as u64 + 1,
                timestamp_us,
                is_capture_time: true,
                receiver_utc_ms: None,
                latitude_deg: record.latitude_deg,
                longitude_deg: record.longitude_deg,
                altitude_m: Some(record.altitude_m),
                velocity_ned_mps: Some(record.velocity_ned_mps),
                speed_mps: north.hypot(east),
                course_rad: None,
                quality: Some(gnss::FixQuality {
                    satellites_used: 0,
                    horizontal_accuracy_m: pn.max(pe),
                    vertical_accuracy_m: pd,
                    speed_accuracy_mps: vn.max(ve).max(vd),
                    position_dop: None,
                    satellites: None,
                }),
            };
            for estimator in &mut estimators {
                assert!(
                    estimator.on_gnss(fix),
                    "GNSS {} rejected at {timestamp_us}: {:?}",
                    fix.sequence,
                    estimator.snapshot().issue,
                );
            }
            gnss_index += 1;
            gnss_next =
                (gnss_index < header.gnss_records).then(|| recording.gnss(gnss_index).unwrap());
            timestamp_us
        };
        if input_epoch_us < next_observation_us {
            continue;
        }
        next_observation_us = input_epoch_us + 1_000_000;
        let state = estimators[0].snapshot();
        assert_eq!(
            state,
            estimators[1].snapshot(),
            "independent replay diverged"
        );
        if let Some(solution) = state.solution {
            let epoch = solution.timestamp_us;
            initialized_us.get_or_insert(epoch);
            if let Some(previous) = previous_solution_us {
                assert!(epoch > previous, "inertial solution stopped advancing");
            }
            previous_solution_us = Some(epoch);
            let ready = state.navigation_usable && state.tilt_ready && state.yaw_ready;
            if ready {
                first_ready_us.get_or_insert(epoch);
                if epoch >= 1_250_000_000 {
                    recovered_ready_us.get_or_insert(epoch);
                }
            }
            if (1_100_000_000..1_122_500_000).contains(&epoch) && ready {
                usable_before += 1;
            }
            if (1_280_000_000..1_310_000_000).contains(&epoch) && ready {
                usable_after += 1;
            }
            if (1_123_000_000..1_249_500_000).contains(&epoch) {
                gap_first_us.get_or_insert(epoch);
                gap_last_us = Some(epoch);
                gap_observations += 1;
                gap_usable += usize::from(state.navigation_usable);
                gap_tilt_ready += usize::from(state.tilt_ready);
                gap_yaw_ready += usize::from(state.yaw_ready);
                let sequence = *gap_gnss_sequence.get_or_insert(state.gnss_sequence);
                assert_eq!(
                    state.gnss_sequence, sequence,
                    "fabricated GNSS during outage"
                );
            }
        }
    }
    assert_eq!((imu_index, gnss_index), (213_790, 3_710));
    assert!(initialized_us.is_some_and(|epoch| epoch < 300_000_000));
    assert!(
        usable_before > 0,
        "no aligned usable solution before the outage"
    );
    assert!(
        usable_after > 0,
        "navigation did not recover after the outage"
    );
    assert!(gap_observations >= 100);
    let gap_span_us = gap_last_us.unwrap() - gap_first_us.unwrap();
    assert!(gap_span_us > 120_000_000);
    for estimator in &estimators {
        let state = estimator.snapshot();
        assert_eq!(state.imu_sequence, 213_790);
        assert_eq!(state.gnss_sequence, 3_710);
        assert_eq!(
            (
                state.rejected_imu,
                state.rejected_gnss,
                state.imu_discontinuities
            ),
            (0, 0, 0)
        );
        assert!(state.solution.unwrap().timestamp_us > 2_148_000_000);
    }
    println!(
        "FULL_PLAYBACK imus=2 imu_per_estimator={imu_index} gnss_per_estimator={gnss_index} \
         initialized_us={initialized_us:?} first_ready_us={first_ready_us:?} \
         usable_before={usable_before} usable_after={usable_after} recovered_ready_us={recovered_ready_us:?} \
         outage_motion_samples={gap_observations} outage_span_us={gap_span_us} \
         outage_navigation_usable={gap_usable} outage_tilt_ready={gap_tilt_ready} outage_yaw_ready={gap_yaw_ready} \
         elapsed_host_s={:.3}",
        started.elapsed().as_secs_f64(),
    );
}
