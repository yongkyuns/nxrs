use super::*;
use std::{
    sync::{mpsc, Arc},
    thread,
};

fn bytes(imu_times: &[u32], gnss_times: &[u32], duration: u32) -> Vec<u8> {
    let mut bytes = Vec::from(*b"NXRSPL01");
    bytes.extend(1u16.to_le_bytes());
    bytes.extend(64u16.to_le_bytes());
    for value in [
        0,
        imu_times.len() as u32,
        gnss_times.len() as u32,
        10_000,
        28,
        64,
        duration,
    ] {
        bytes.extend(value.to_le_bytes());
    }
    for value in [191_158u64, 64, 64 + 28 * imu_times.len() as u64] {
        bytes.extend(value.to_le_bytes());
    }
    for time in imu_times {
        bytes.extend(time.to_le_bytes());
        for value in [0.1f32, -0.2, 0.3, 1.0, 2.0, -9.8] {
            bytes.extend(value.to_le_bytes());
        }
    }
    for time in gnss_times {
        bytes.extend(time.to_le_bytes());
        for value in [43.0f64, -79.0, 140.0] {
            bytes.extend(value.to_le_bytes());
        }
        for value in [1.0f32, 2.0, 0.5, 3.0, 3.0, 5.0, 0.2, 0.2, 0.2] {
            bytes.extend(value.to_le_bytes());
        }
    }
    bytes
}

fn recording(bytes: Vec<u8>, count: usize) -> &'static Recording {
    Box::leak(Box::new(Recording::new(
        Box::leak(bytes.into_boxed_slice()),
        count,
    )))
}

#[test]
fn decodes_units_capture_times_and_long_gnss_gaps() {
    let mut data = bytes(&[0, 10_049, 20_099], &[1_000, 127_501_000], 127_501_000);
    data[24..28].copy_from_slice(&10_050_u32.to_le_bytes());
    let rec = recording(data, 2);
    assert_eq!(rec.header().unwrap().source_start_us, 191_158);
    assert_eq!(rec.imu(1).unwrap().offset_us, 10_049);
    assert_eq!(rec.imu(0).unwrap().accel_mps2, [1.0, 2.0, -9.8]);
    let gnss = rec.gnss(1).unwrap();
    assert_eq!(gnss.offset_us - rec.gnss(0).unwrap().offset_us, 127_500_000);
    assert_eq!(gnss.velocity_ned_mps, [1.0, 2.0, 0.5]);
    assert_eq!(gnss.position_std_m, [3.0, 3.0, 5.0]);
    assert_eq!(gnss.altitude_m, 140.0);
}

#[test]
fn imu_capture_intervals_match_the_reported_nominal_period() {
    for interval in [9_999, 10_000, 10_001] {
        let rec = recording(bytes(&[0, interval], &[0], 20_000), 1);
        assert_eq!(rec.imu(1).unwrap().offset_us, interval);
    }
    for interval in [0, 1, 9_998, 10_002, 20_000] {
        let rec = recording(bytes(&[0, interval], &[0], 20_000), 1);
        assert_eq!(rec.imu(1), Err(Error::InvalidData), "interval {interval}");
    }
    let rec = recording(bytes(&[10_000, 9_999], &[0], 20_000), 1);
    assert_eq!(rec.imu(1), Err(Error::InvalidData));
}

#[test]
fn rejects_corrupt_extents_versions_and_measurements() {
    let original = bytes(&[0, 10_000], &[5_000], 20_000);
    for offset in [0, 8, 10, 12, 16, 20, 24, 28, 32, 48, 56] {
        let mut corrupt = original.clone();
        corrupt[offset] = 255;
        if offset == 24 {
            corrupt[24..28].fill(0);
        }
        assert_eq!(
            recording(corrupt, 1).header(),
            Err(Error::InvalidData),
            "offset {offset}"
        );
    }
    for length in [0, 63, original.len() - 1, original.len() + 1] {
        let mut corrupt = original.clone();
        corrupt.resize(length, 0);
        assert_eq!(recording(corrupt, 1).header(), Err(Error::InvalidData));
    }
    let mut corrupt = original.clone();
    corrupt[68..72].copy_from_slice(&f32::NAN.to_le_bytes());
    assert_eq!(recording(corrupt, 1).imu(0), Err(Error::InvalidData));
    assert_eq!(
        recording(bytes(&[10, 10], &[5], 20), 1).imu(1),
        Err(Error::InvalidData)
    );
    assert_eq!(
        recording(bytes(&[0], &[10, 9], 20), 1).gnss(1),
        Err(Error::InvalidData)
    );
    let mut corrupt = original;
    corrupt[160..164].copy_from_slice(&0f32.to_le_bytes());
    assert_eq!(recording(corrupt, 1).gnss(0), Err(Error::InvalidData));
}

#[test]
fn all_workers_share_one_epoch_and_wait_for_the_last_device() {
    let rec = recording(bytes(&[0], &[0], 50_000), 2);
    let leases = [
        rec.lease_imu(0).unwrap(),
        rec.lease_imu(1).unwrap(),
        rec.lease_gnss().unwrap(),
    ];
    assert!(matches!(rec.lease_imu(0), Err(Error::Busy)));
    let (tx, rx) = mpsc::channel();
    let spawn = |endpoint: Endpoint| {
        let tx = tx.clone();
        thread::spawn(move || {
            tx.send(endpoint.wait(0, &AtomicBool::new(false)).unwrap().unwrap())
                .unwrap();
        })
    };
    let first = spawn(leases[0].endpoint());
    let second = spawn(leases[1].endpoint());
    assert!(matches!(
        rx.recv_timeout(Duration::from_millis(20)),
        Err(mpsc::RecvTimeoutError::Timeout)
    ));
    let third = spawn(leases[2].endpoint());
    let epochs = [
        rx.recv_timeout(Duration::from_secs(1)).unwrap(),
        rx.recv().unwrap(),
        rx.recv().unwrap(),
    ];
    assert_eq!(epochs, [epochs[0]; 3]);
    for worker in [first, second, third] {
        worker.join().unwrap();
    }
}

#[test]
fn stop_interrupts_both_the_start_barrier_and_a_long_outage() {
    for started in [false, true] {
        let rec = recording(bytes(&[0], &[0], 10_000_000), 1);
        let imu = rec.lease_imu(0).unwrap();
        let endpoint = imu.endpoint();
        let stop = Arc::new(AtomicBool::new(false));
        let worker_stop = stop.clone();
        let worker = thread::spawn(move || endpoint.wait(10_000_000, &worker_stop));
        let gnss = started.then(|| rec.lease_gnss().unwrap());
        if let Some(gnss) = &gnss {
            gnss.endpoint().wait(0, &AtomicBool::new(false)).unwrap();
        }
        let before = Instant::now();
        stop.store(true, Ordering::Release);
        endpoint.wake().unwrap();
        assert_eq!(worker.join().unwrap(), Ok(None));
        assert!(before.elapsed() < Duration::from_secs(1));
    }
}

#[test]
fn stopping_one_worker_ends_the_recording_without_faulting_its_peers() {
    for stop_observed_before_wake in [false, true] {
        let rec = recording(bytes(&[0], &[0], 50_000), 1);
        let imu = rec.lease_imu(0).unwrap();
        let gnss = rec.lease_gnss().unwrap();
        let endpoint = imu.endpoint();
        if stop_observed_before_wake {
            assert_eq!(endpoint.wait(0, &AtomicBool::new(true)), Ok(None));
        } else {
            endpoint.wake().unwrap();
        }
        drop(imu);
        assert_eq!(gnss.endpoint().wait(0, &AtomicBool::new(false)), Ok(None));
        assert!(matches!(rec.lease_imu(0), Err(Error::Busy)));
        drop(gnss);
        assert!(rec.lease_imu(0).is_ok());
    }
}

#[test]
fn failed_setup_releases_the_group_and_old_endpoints_cannot_rejoin() {
    let rec = recording(bytes(&[0], &[0], 50_000), 1);
    let imu = rec.lease_imu(0).unwrap();
    let old = imu.endpoint();
    let gnss = rec.lease_gnss().unwrap();
    drop(gnss); // Equivalent to failure to spawn the last acquisition worker.
    assert_eq!(
        old.wait(0, &AtomicBool::new(false)),
        Err(Error::Interrupted)
    );
    assert!(matches!(rec.lease_gnss(), Err(Error::Busy)));
    drop(imu);
    let _reopened = rec.lease_imu(0).unwrap();
    old.wake().unwrap();
    assert_eq!(
        old.wait(0, &AtomicBool::new(false)),
        Err(Error::Interrupted)
    );
    assert!(rec.lease_gnss().is_ok());
}

#[test]
fn normal_eof_of_one_stream_does_not_cancel_the_other() {
    let rec = recording(bytes(&[0], &[0], 20_000), 1);
    let imu = rec.lease_imu(0).unwrap();
    let gnss = rec.lease_gnss().unwrap();
    let imu_endpoint = imu.endpoint();
    let worker = thread::spawn(move || imu_endpoint.finish(&AtomicBool::new(false)));
    gnss.endpoint().wait(0, &AtomicBool::new(false)).unwrap();
    assert_eq!(worker.join().unwrap(), Ok(()));
    drop(imu);
    assert_eq!(gnss.endpoint().finish(&AtomicBool::new(false)), Ok(()));
    drop(gnss);
    assert!(rec.lease_imu(0).is_ok());
}
