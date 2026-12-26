//! Optional instrumentation of the actual capture publication boundary.
//! Test orchestration belongs to the consumer; normal record calls are unchanged.
use super::{Capture, CapturePublisher, Version, offer_measurement};
use crate::observations::Measurement;
pub use messaging::pooled::{Rejected, Stage};

/// Publish with hooks inside the reserved capture pool.
///
/// # Panics
/// Panics if export storage was not reserved or the measurement uses a different
/// source. This instruments scalar pool publication; it does not update UTC state.
pub fn record_with_hooks(
    publisher: &mut CapturePublisher,
    measurement: Measurement,
    mut hook: impl FnMut(Stage),
) -> Result<(), Rejected> {
    let source = match measurement {
        Measurement::Imu(index, _) => {
            assert!(index < 2);
            index
        }
        Measurement::Gnss(_) => 2,
        Measurement::Temperature(_, _) => {
            panic!("raw-motion publication probe expects a motion or GNSS record")
        }
    };
    assert_eq!(
        source,
        usize::from(publisher.source),
        "capture source mismatch"
    );
    let shared = &publisher.shared;
    let publisher = publisher
        .publisher
        .as_mut()
        .expect("capture probe requires reserved storage");
    let epoch = publisher.captured_epoch();
    let extended = source == 2
        && shared
            .extended_gnss
            .load(std::sync::atomic::Ordering::Relaxed);
    offer_measurement(
        publisher,
        epoch,
        measurement,
        extended,
        |publisher, epoch, record| publisher.offer_with_hooks(epoch, record, &mut hook),
    )
}

/// Number of published slots awaiting the encoder.
pub fn ready_slots(capture: &Capture) -> usize {
    capture.ready_slots()
}

/// Exercise negotiated temperature recording in host allocation qualification.
pub fn enable_temperature_capture(
    capture: &mut Capture,
    version: Version,
) -> std::io::Result<bool> {
    capture.enable_version_with_temperatures(version, true)
}
