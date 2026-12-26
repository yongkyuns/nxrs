#![forbid(unsafe_code)]

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TimestampSource {
    /// Estimate anchored to a timestamped FIFO watermark edge.
    Watermark,
    /// Estimate bounded by the observed FIFO-read window.
    Periodic,
}

/// Normalized relative light intensity. Timestamps estimate individual
/// acquisition times on the shared device clock, independent of FIFO wake rate.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Sample {
    pub sequence: u64,
    pub timestamp_us: u64,
    /// Nominal configured sampling interval.
    pub sample_interval_us: u32,
    /// Observation-derived timing uncertainty. Sensor oscillator and optical
    /// conversion delay must be qualified independently on the actual target.
    pub timestamp_uncertainty_us: u32,
    pub timestamp_source: TimestampSource,
    pub relative_intensity: f32,
}

impl Sample {
    /// Convert the captured device timestamp to the caller's wait clock.
    /// Include the observation-derived sensor estimate uncertainty in the
    /// conversion bound; physical optical timing still requires qualification.
    pub fn local_instant(self) -> Option<(std::time::Instant, std::time::Duration)> {
        let (instant, conversion) = acquisition::capture_instant(self.timestamp_us)?;
        Some((
            instant,
            conversion.checked_add(std::time::Duration::from_micros(u64::from(
                self.timestamp_uncertainty_us,
            )))?,
        ))
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum DeviceError {
    Unsupported,
    Busy,
    Io,
    InvalidData,
    Timeout,
    SignalFault,
    /// Continuity cannot be established. Missing extent is unknown.
    Gap,
    Timing,
    Delivery(messaging::DeliveryError),
}

impl From<peripheral::ppg::Error> for DeviceError {
    fn from(error: peripheral::ppg::Error) -> Self {
        use peripheral::ppg::Error;
        match error {
            Error::Unsupported => Self::Unsupported,
            Error::Io => Self::Io,
            Error::NotReady | Error::Timeout => Self::Timeout,
            Error::InvalidData => Self::InvalidData,
            Error::SignalFault => Self::SignalFault,
            Error::Gap => Self::Gap,
            Error::Timing => Self::Timing,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Fault {
    /// First sequence in this session not delivered to the destination.
    /// None when the worker failed without returning its state.
    pub next_sequence: Option<u64>,
    pub capture: Option<DeviceError>,
    pub retirement: Option<DeviceError>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum JoinError {
    /// Cancellation could not establish quiescence; retry with the same handle.
    Pending,
    Fault(Fault),
}

/// Faults are retained through join even when the sink rejects delivery.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Event {
    Sample(Sample),
    Failed(Fault),
}

pub trait Session {
    fn request_stop(&mut self) -> Result<(), DeviceError>;
    fn is_finished(&self) -> bool;
    fn join(&mut self) -> Result<(), JoinError>;
}

/// Reserved for the canonical device construction and qualification.
pub trait Sealed {}

pub trait Device: Sealed + Sync {
    fn id(&self) -> &'static str;
    fn open(
        &'static self,
        sink: impl FnMut(Event) -> messaging::DeliveryResult<Event> + Send + 'static,
    ) -> Result<
        (
            impl Session + Send + 'static,
            peripheral::ppg::AppliedConfig,
        ),
        DeviceError,
    >;
}
