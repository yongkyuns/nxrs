#[test]
fn sensor_hals_fail_without_selected_providers() {
    assert_eq!(
        imu::stream::start(device::imu(), |_| Ok(())).err(),
        Some(imu::DeviceError::Unsupported)
    );
    assert_eq!(
        gnss::stream::start(device::gnss::primary_gnss(), |_| Ok(())).err(),
        Some(gnss::DeviceError::Unsupported)
    );
}
