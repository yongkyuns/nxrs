use super::*;

#[cfg(not(any(platform = "nuttx", platform = "mock")))]
#[test]
fn unconfigured_never_silently_selects_a_mock() {
    assert!(matches!(open(), Err(DeviceError::Unsupported)));
}

#[cfg(platform = "mock")]
#[test]
fn portable_consumer_uses_only_the_capability() {
    let _fixture = crate::test_support::fixture();
    let mut leds = open().unwrap();
    assert!(leds.supported().contains(0));
    leds.set(0, true).unwrap();
    leds.set(0, false).unwrap();
    assert_eq!(leds.set(1, true), Err(DeviceError::Unsupported));
    assert!(matches!(open(), Err(DeviceError::Busy)));
    // A different task observes the same physical ownership guard.
    std::thread::spawn(|| assert!(matches!(open(), Err(DeviceError::Busy))))
        .join()
        .unwrap();
    drop(leds);
    open().unwrap().set(0, true).unwrap();
}
