//! Recorded Cortex-M33 navigation qualification at the same HAL/service boundaries as Motion Tracker.
use acquisition::playback::Recording;
use navigation::{EstimatorIssue, FusionConfig, FusionHandle, FusionService};
use std::io::{self, Write};
use std::time::{Duration, Instant};

static RECORDING: Recording = Recording::new(
    include_bytes!(concat!(env!("OUT_DIR"), "/recording.bin")),
    1,
);
static IMU: imu::construction::playback::Instance =
    imu::construction::playback::Instance::new("motion", &RECORDING, 0);
static GNSS: gnss::construction::playback::Instance =
    gnss::construction::playback::Instance::new("navigation", &RECORDING);

fn report(handle: &mut FusionHandle) -> bool {
    if let Some(snapshot) = handle.latest().unwrap() {
        if let Some(estimate) = snapshot.estimates[0] {
            log::info!(
                "IMU 1 {:?}, fresh={}, usable={}, tilt={}, yaw={}, t_us={:?}, seq={}/{}, gaps={}, rejected={}/{}, issue={:?}",
                estimate.state,
                snapshot.fresh[0],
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
            return estimate.imu_sequence > 0 && estimate.gnss_sequence > 0;
        }
    }
    false
}

unsafe extern "C" {
    fn replay_cpu_sample(values: *mut u64) -> i32;
    fn replay_heap_begin() -> i32;
    fn replay_heap_sample(values: *mut u64) -> i32;
}

fn measure() {
    let mut values = [0_u64; 3];
    // SAFETY: the synchronous fixture operation fills exactly three scalars.
    assert_eq!(unsafe { replay_cpu_sample(values.as_mut_ptr()) }, 0);
    println!(
        "REPLAY_CPU elapsed_us={} idle_us={} fusion_us={}",
        values[0], values[1], values[2]
    );
}

fn main() {
    let header = RECORDING.header().expect("valid recording");
    logging::install(log::LevelFilter::Info, |_, line| {
        io::stdout().lock().write_all(line.as_bytes()).unwrap();
    })
    .unwrap();
    // Match the normal single-IMU Motion Tracker release configuration.
    let freshness = Duration::from_millis(500);
    let (service, inputs) = FusionService::with_config(FusionConfig {
        fresh_for: freshness,
        ..FusionConfig::default()
    });
    let mut fusion = service.start().unwrap();
    let imu_failure = inputs.imu.clone();
    let (imu_publisher, _imu_readers) = imu::stream::publication::<2>(freshness);
    let (gnss_publisher, _gnss_readers) = gnss::stream::publication::<2>(Duration::from_secs(2));
    let mut imu = imu::stream::start_published(&IMU, imu_publisher, move |event| {
        inputs.imu.accept(event.value)
    })
    .unwrap();
    let mut gnss = gnss::stream::start_published(&GNSS, gnss_publisher, move |event| {
        inputs.gnss.accept(event.value)
    })
    .unwrap();
    let origin = Instant::now();
    let duration = Duration::from_micros(header.duration_us.into());
    println!(
        "NXRS_PLAYBACK_HEAP active\n{}",
        std::fs::read_to_string("/proc/meminfo").unwrap()
    );
    measure();
    let mut allocation_start = None;
    let mut steady_requests = None;
    for second in 0..=duration.as_secs() {
        std::thread::sleep(
            (origin + Duration::from_secs(second)).saturating_duration_since(Instant::now()),
        );
        if report(&mut fusion) && allocation_start.is_none() {
            // The playback workers have both delivered data. Start the native
            // request window after initialization and first use.
            assert_eq!(unsafe { replay_heap_begin() }, 0);
            allocation_start = Some(origin.elapsed());
        }
        if second % 10 == 0 && second > 0 && second < duration.as_secs() {
            measure();
        }
        if second + 1 == duration.as_secs() {
            // Stop the steady window while both recorded sources are live.
            // EOF causes the acquisition tasks to retire independently.
            let mut requests = [0_u64; 4];
            assert_eq!(unsafe { replay_heap_sample(requests.as_mut_ptr()) }, 0);
            steady_requests = Some((origin.elapsed(), requests));
        }
    }
    // The acquisition barrier owns the replay epoch. The command's own clock
    // can start before it, and the final numerical update can publish later.
    let deadline = Instant::now() + Duration::from_secs(2);
    loop {
        if let Some(estimate) = fusion
            .latest()
            .unwrap()
            .and_then(|snapshot| snapshot.estimates[0])
        {
            if estimate.imu_sequence == header.imu_records as u64
                && estimate.gnss_sequence == header.gnss_records as u64
            {
                assert_eq!(estimate.issue, None);
                assert_eq!((estimate.rejected_imu, estimate.rejected_gnss), (0, 0));
                assert_eq!(estimate.imu_discontinuities, 0);
                println!(
                    "REPLAY_DRAINED imu={} gnss={}",
                    estimate.imu_sequence, estimate.gnss_sequence
                );
                break;
            }
        }
        assert!(Instant::now() < deadline, "recorded input did not drain");
        std::thread::sleep(Duration::from_millis(10));
    }
    let started = allocation_start.expect("both sources delivered during replay");
    let (ended, requests) = steady_requests.expect("steady allocation window");
    let mut drained = [0_u64; 4];
    assert_eq!(unsafe { replay_heap_sample(drained.as_mut_ptr()) }, 0);
    println!(
        "REPLAY_ALLOC begin_ms={} end_ms={} imu={} gnss={} fusion={} total={}",
        started.as_millis(),
        ended.as_millis(),
        requests[0],
        requests[1],
        requests[2],
        requests[3],
    );
    let retired: [u64; 4] = std::array::from_fn(|index| drained[index] - requests[index]);
    println!(
        "REPLAY_ALLOC_EOF imu={} gnss={} fusion={} total={}",
        retired[0], retired[1], retired[2], retired[3],
    );
    assert_eq!(
        &requests[..3],
        &[0, 0, 0],
        "native allocation during steady replay"
    );
    measure();
    let (imu_dropped, gnss_dropped) = (imu.dropped(), gnss.dropped());
    imu.join().unwrap();
    gnss.join().unwrap();
    println!("REPLAY_HAL_DROPS imu={imu_dropped} gnss={gnss_dropped}");
    assert_eq!((imu_dropped, gnss_dropped), (0, 0));
    // Exercise filter replacement after the full-rate window. Leave time for
    // the one-second native stack monitor to sample the retiring worker.
    imu_failure.fail();
    std::thread::sleep(Duration::from_secs(2));
    let retired = fusion.latest().unwrap().unwrap();
    let estimate = retired.estimates[0].unwrap();
    assert_eq!(estimate.issue, Some(EstimatorIssue::SourceFailed));
    assert!(estimate.solution.is_none() && !estimate.navigation_usable);
    assert!(retired.selected().is_none());
    println!("REPLAY_SOURCE_RETIRED");
    let stats = fusion.stop().unwrap();
    println!(
        "stopped inputs={} outputs={} continuity_resets={}",
        stats.inputs, stats.outputs, stats.continuity_resets
    );
    assert_eq!(
        stats.inputs,
        header.imu_records as u64 + header.gnss_records as u64
    );
    assert_eq!(stats.continuity_resets, 0);
    println!("REPLAY_JOINED");
}
