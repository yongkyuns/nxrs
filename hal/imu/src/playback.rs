//! Recorded IMU samples through the ordinary device/session contract.
use crate::{session, AppliedConfig, Config, DeviceError, Event, ImuSample, Session};
use acquisition::playback::{Error, Recording};

/// Catalogue-only constructors exposed through the selected HAL boundary.
pub mod construction {
    pub use super::Instance;
    pub use crate::platform::unbound::devices::secondary as unavailable_secondary;
}

/// Canonical replay IMU owning the exclusive lifetime of a recorded stream.
pub struct Instance {
    id: &'static str,
    recording: &'static Recording,
    index: usize,
}

impl Instance {
    /// Create a static replay device using its ID and prepared recording.
    pub const fn new(
        id: &'static str,
        recording: &'static Recording,
        index: usize,
    ) -> Self {
        Self {
            id,
            recording,
            index,
        }
    }
}

impl crate::api::Sealed for Instance {}
impl crate::Device for Instance {
    fn id(&self) -> &'static str {
        self.id
    }

    fn default_config(&self) -> Result<Config, DeviceError> {
        let period = self.recording.header().map_err(map_error)?.imu_period_us;
        let rate = 1_000_000_000u32.div_ceil(period);
        Ok(Config {
            min_rate_millihz: rate,
            max_rate_millihz: rate,
            accel_range_g: 4,
            gyro_range_dps: 2000,
            max_delivery_interval_us: period,
        })
    }

    fn resolve(&self, config: Config) -> Result<AppliedConfig, DeviceError> {
        let defaults = self.default_config()?;
        if config.accel_range_g != defaults.accel_range_g
            || config.gyro_range_dps != defaults.gyro_range_dps
        {
            return Err(DeviceError::Unsupported);
        }
        peripheral::imu::select_rate(config, [defaults.min_rate_millihz], core::convert::identity)
            .map(|(_, applied)| applied)
            .map_err(Into::into)
    }

    fn open<S: FnMut(Event) -> messaging::DeliveryResult<Event> + Send + 'static>(
        &'static self,
        config: Config,
        sink: S,
    ) -> Result<(impl Session + Send + 'static, AppliedConfig), DeviceError> {
        let applied = self.resolve(config)?;
        let header = self.recording.header().map_err(map_error)?;
        let lease = self.recording.lease_imu(self.index).map_err(map_error)?;
        let endpoint = lease.endpoint();
        session::start(
            session::ACQUISITION_STACK_BYTES,
            endpoint,
            (sink, lease),
            move |stop, emit| {
                for index in 0..header.imu_records {
                    let record = self
                        .recording
                        .imu(index)
                        .inspect_err(|_| endpoint.fail())
                        .map_err(map_error)?;
                    let Some(timestamp_us) =
                        endpoint.wait(record.offset_us, stop).map_err(map_error)?
                    else {
                        return Ok(());
                    };
                    if index == 0 {
                        log::info!(target: "imu::playback",
                            "playback id={} capture_us={} duration_us={} imu_records={} gnss_records={}",
                            self.id, timestamp_us - u64::from(record.offset_us), header.duration_us,
                            header.imu_records, header.gnss_records);
                    }
                    if !emit(Event::Sample(ImuSample {
                        sequence: index as u64 + 1,
                        timestamp_us,
                        is_capture_time: true,
                        sample_interval_us: header.imu_period_us,
                        accel_mps2: record.accel_mps2,
                        gyro_rps: record.gyro_rps,
                    })) {
                        return Ok(());
                    }
                }
                endpoint.finish(stop).map_err(map_error)
            },
        )
        .map(|worker| (worker, applied))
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
