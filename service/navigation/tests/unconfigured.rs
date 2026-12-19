use gnss_service::GnssService;
use imu_service::ImuService;

#[test]
fn sensor_services_fail_without_selected_providers() {
    assert_eq!(
        ImuService::new()
            .start_on(device::imu::primary_imu(), |_| Ok(()))
            .err(),
        Some(imu::DeviceError::Unsupported)
    );
    assert_eq!(
        GnssService::new()
            .start_on(device::gnss::primary_gnss(), |_| Ok(()))
            .err(),
        Some(gnss::DeviceError::Unsupported)
    );
}
