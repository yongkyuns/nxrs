//! Recorded fixes through the ordinary GNSS device/session contract.
use crate::{session, DeviceError, Event, FixQuality, GnssFix, Session};
use acquisition::playback::{Error, Recording};

/// Catalogue-only constructors exposed through the selected HAL boundary.
pub mod construction {
    pub use super::Instance;
}

/// Canonical replay receiver with exclusive acquisition of a recorded stream.
pub struct Instance {
    id: &'static str,
    recording: &'static Recording,
}

impl Instance {
    /// Create a static replay receiver using its device ID and prepared recording.
    pub const fn new(id: &'static str, recording: &'static Recording) -> Self {
        Self {
            id,
            recording,
        }
    }
}

impl crate::api::Sealed for Instance {}
impl crate::Device for Instance {
    fn id(&self) -> &'static str {
        self.id
    }

    fn open<S: FnMut(Event) -> messaging::DeliveryResult<Event> + Send + 'static>(
        &'static self,
        sink: S,
    ) -> Result<impl Session + Send + 'static, DeviceError> {
        let header = self.recording.header().map_err(map_error)?;
        let lease = self.recording.lease_gnss().map_err(map_error)?;
        let endpoint = lease.endpoint();
        session::start(
            session::ACQUISITION_STACK_BYTES,
            endpoint,
            (sink, lease),
            move |stop, emit| {
                for index in 0..header.gnss_records {
                    let record = self
                        .recording
                        .gnss(index)
                        .inspect_err(|_| endpoint.fail())
                        .map_err(map_error)?;
                    let Some(timestamp_us) =
                        endpoint.wait(record.offset_us, stop).map_err(map_error)?
                    else {
                        return Ok(());
                    };
                    // The HAL currently exposes scalar receiver uncertainty. A
                    // maximum preserves an upper bound for unequal input axes.
                    let [pn, pe, pd] = record.position_std_m;
                    let [vn, ve, vd] = record.velocity_std_mps;
                    let [north, east, _] = record.velocity_ned_mps;
                    if !emit(Event::Fix(GnssFix {
                        sequence: index as u64 + 1,
                        timestamp_us,
                        is_capture_time: true,
                        receiver_utc_ms: None,
                        latitude_deg: record.latitude_deg,
                        longitude_deg: record.longitude_deg,
                        altitude_m: Some(record.altitude_m),
                        velocity_ned_mps: Some(record.velocity_ned_mps),
                        speed_mps: north.hypot(east),
                        course_rad: None,
                        quality: Some(FixQuality {
                            satellites_used: 0,
                            horizontal_accuracy_m: pn.max(pe),
                            vertical_accuracy_m: pd,
                            speed_accuracy_mps: vn.max(ve).max(vd),
                            position_dop: None,
                            satellites: None,
                        }),
                    })) {
                        return Ok(());
                    }
                }
                endpoint.finish(stop).map_err(map_error)
            },
        )
        .map_err(|_| DeviceError::Io)
    }
}

fn map_error(error: Error) -> DeviceError {
    match error {
        Error::InvalidData => DeviceError::InvalidData,
        Error::Busy => DeviceError::Busy,
        Error::Interrupted => DeviceError::Io,
    }
}
