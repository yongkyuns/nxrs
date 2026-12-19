use gnss_service::GnssService;
use imu::{Device, Session};
use imu_service::ImuService;
use messaging::{
    control::{Control, ControlRequest, RequestError},
    reading::Reading,
};
use navigation::{FusionConfig, FusionHandle, FusionService, FusionSnapshot, HealthService};
use std::time::{Duration, Instant};

// These cases share the profile's canonical sensors and must join before reuse.
static PRIMARY: std::sync::Mutex<()> = std::sync::Mutex::new(());

#[test]
fn publication_open_failure_remains_terminal_after_the_callback_is_dropped() {
    let _primary = PRIMARY.lock().unwrap();
    let device = device::imu::primary_imu();
    let mut occupied = device.open_default(|_| Ok(())).unwrap();
    let (publisher, [mut owner, mut other]) = imu_service::publication::<2>(Duration::from_secs(1));
    assert_eq!(
        ImuService::new()
            .start_published_on(device, publisher, |_| Ok(()))
            .err(),
        Some(imu::DeviceError::Busy)
    );
    occupied.request_stop().unwrap();
    occupied.join().unwrap();
    assert_eq!(owner.reading(Instant::now()), Reading::Fault);
    assert_eq!(other.reading(Instant::now()), Reading::Fault);
}

#[test]
fn sensor_services_publish_independently_without_navigation() {
    let _primary = PRIMARY.lock().unwrap();
    let (publisher, [mut reader]) = imu_service::publication::<1>(Duration::from_secs(1));
    let mut imu = ImuService::new()
        .start_published_on(device::imu::primary_imu(), publisher, |_| Ok(()))
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(2);
    loop {
        if matches!(reader.reading(Instant::now()), Reading::Live(_)) {
            break;
        }
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(10));
    }
    imu.stop().unwrap();
    assert!(imu.is_quiescent());
    let (publisher, [mut reader]) = gnss_service::publication::<1>(Duration::from_secs(1));
    let (tx, rx) = std::sync::mpsc::sync_channel(1);
    let mut gnss = GnssService::new()
        .start_published_on(device::gnss::primary_gnss(), publisher, move |event| {
            if matches!(event.value, gnss::Event::Fix(_) | gnss::Event::NoFix) {
                let _ = tx.try_send(());
            }
            Ok(())
        })
        .unwrap();
    rx.recv_timeout(Duration::from_secs(2)).unwrap();
    assert!(matches!(
        reader.reading(Instant::now()),
        Reading::Live(_) | Reading::Stale
    ));
    gnss.stop().unwrap();
    assert!(gnss.is_quiescent());
}

fn start_waking(service: FusionService) -> FusionHandle {
    let caller = std::thread::current();
    service.start_with_wake(move || caller.unpark()).unwrap()
}
fn next_snapshot(fusion: &mut FusionHandle, deadline: Instant) -> FusionSnapshot {
    loop {
        if let Some(snapshot) = fusion.try_latest().unwrap() {
            return snapshot;
        }
        let remaining = deadline.saturating_duration_since(Instant::now());
        assert!(!remaining.is_zero(), "fusion snapshot timed out");
        std::thread::park_timeout(remaining);
    }
}
fn request(control: &mut Control, command: ControlRequest) -> messaging::control::RequestId {
    let deadline = Instant::now() + Duration::from_secs(2);
    loop {
        match control.try_request(command) {
            Ok(id) => return id,
            Err(RequestError::Full) => {
                assert!(Instant::now() < deadline);
                std::thread::park_timeout(Duration::from_millis(2));
            }
            Err(error) => panic!("request failed: {error:?}"),
        }
    }
}

#[test]
fn retained_commands_and_ordered_navigation_share_existing_wait_points() {
    let _primary = PRIMARY.lock().unwrap();
    let (fusion, inputs) = FusionService::with_config(FusionConfig {
        inbox_capacity: 8,
        publish_every_imu: 2,
        ..FusionConfig::default()
    });
    let mut fusion = start_waking(fusion);
    let wake = std::thread::current();
    let (mut imu, mut imu_control) = ImuService::new()
        .start_controlled_on(
            device::imu::primary_imu(),
            move |event| inputs.imu.accept(event),
            move || wake.unpark(),
        )
        .unwrap();
    let wake = std::thread::current();
    let (mut gnss, mut gnss_control) = GnssService::new()
        .start_controlled_on(
            device::gnss::primary_gnss(),
            move |event| inputs.gnss.accept(event),
            move || wake.unpark(),
        )
        .unwrap();
    assert_eq!(
        device::imu::primary_imu().open_default(|_| Ok(())).err(),
        Some(imu::DeviceError::Busy)
    );
    let deadline = Instant::now() + Duration::from_secs(2);
    let state = loop {
        let state = next_snapshot(&mut fusion, deadline).estimates[0].unwrap();
        if (state.imu_sequence != 0 || state.rejected_imu != 0)
            && (state.gnss_sequence != 0 || state.rejected_gnss != 0)
        {
            break state;
        }
        assert!(Instant::now() < deadline);
    };
    assert!(HealthService::default().observe(state).observations > 0);
    assert!(!state.navigation_usable);
    // A second independent IMU retains its own lifecycle and control.
    let (other_fusion, other_inputs) = FusionService::new();
    let mut other_fusion = start_waking(other_fusion);
    let (mut other, other_control) = ImuService::new()
        .start_controlled_on(
            device::imu::secondary(),
            move |event| other_inputs.imu.accept(event),
            || {},
        )
        .unwrap();
    assert!(
        next_snapshot(&mut other_fusion, Instant::now() + Duration::from_secs(2)).estimates[0]
            .unwrap()
            .rejected_imu
            > 0
    );
    for command in [
        ControlRequest::Pause,
        ControlRequest::Resume,
        ControlRequest::Status,
    ] {
        for control in [&mut imu_control, &mut gnss_control] {
            let id = request(control, command);
            assert_eq!(
                control.try_request(ControlRequest::Status),
                Err(RequestError::Busy)
            );
            let reply = control.try_completion().unwrap();
            assert_eq!(reply.id, id);
            assert_eq!(reply.request, command);
            assert_eq!(
                reply.result.unwrap().sampling,
                command != ControlRequest::Pause
            );
        }
        if command == ControlRequest::Pause {
            let paused = imu_control.status().unwrap().stats.produced;
            std::thread::sleep(Duration::from_millis(25));
            assert_eq!(imu_control.status().unwrap().stats.produced, paused);
            assert!(other_control.status().unwrap().sampling);
        }
    }
    other.stop().unwrap();
    assert!(other_control.status().unwrap().stats.produced > 0);
    other_fusion.stop().unwrap();
    imu.stop().unwrap();
    gnss.stop().unwrap();
    assert!(imu_control.status().unwrap().stats.produced > 0);
    assert!(gnss_control.status().unwrap().stats.produced > 0);
    assert!(fusion.stop().unwrap().inputs >= 2);
    device::imu::primary_imu()
        .open_default(|_| Ok(()))
        .unwrap()
        .join()
        .unwrap();
}
