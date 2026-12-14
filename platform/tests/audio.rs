#![cfg(feature = "audio")]
use audio::Device;

#[test]
fn named_audio_access_reuses_the_hal_instance() {
    let primary = device::audio::primary_audio();
    assert_eq!(primary.id(), "audio");
    assert!(std::ptr::eq(primary, device::audio::audio()));
    assert!(std::ptr::eq(primary, audio::construction::primary()));
}

#[cfg(not(device_binding = "audio:nuttx"))]
#[test]
fn unbound_audio_access_preserves_unsupported_capture_and_streaming() {
    assert!(matches!(
        device::audio::primary_audio().open(),
        Err(audio::DeviceError::Unsupported)
    ));
    assert!(matches!(
        device::audio::primary_audio().stream(16 * 1024),
        Err(audio::DeviceError::Unsupported)
    ));
}
