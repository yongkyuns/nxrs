use super::*;

#[test]
fn named_accessors_share_one_permanent_device() {
    let primary = construction::primary();
    assert_eq!(primary.id(), "led");
    assert!(core::ptr::eq(primary, construction::devices::led()));
    assert!(core::ptr::eq(primary, construction::devices::primary_led()));
}

#[cfg(not(any(platform = "nuttx", platform = "mock")))]
#[test]
fn unconfigured_never_silently_selects_a_mock() {
    assert!(matches!(open(), Err(DeviceError::Unsupported)));
    assert!(matches!(
        construction::primary().open(),
        Err(DeviceError::Unsupported)
    ));
}

#[cfg(platform = "mock")]
#[test]
fn portable_consumer_uses_only_the_capability() {
    let _fixture = crate::test_support::fixture();
    let primary = construction::devices::primary_led();
    let mut leds = primary.open().unwrap();
    assert!(leds.supported().contains(0));
    leds.set(0, true).unwrap();
    leds.set(0, false).unwrap();
    assert_eq!(leds.set(1, true), Err(DeviceError::Unsupported));
    {
        let mut independent = MockLeds::default();
        independent.set(0, true).unwrap();
    }
    assert!(matches!(open(), Err(DeviceError::Busy)));
    assert!(matches!(
        construction::devices::led().open(),
        Err(DeviceError::Busy)
    ));
    // A different task observes the same physical ownership guard.
    std::thread::spawn(|| assert!(matches!(open(), Err(DeviceError::Busy))))
        .join()
        .unwrap();
    drop(leds);
    let mut leds = open().unwrap();
    assert!(matches!(primary.open(), Err(DeviceError::Busy)));
    leds.set(0, true).unwrap();
    drop(leds);
    primary.open().unwrap().set(0, false).unwrap();
}
