#![forbid(unsafe_code)]

/// Source of the estimated optical acquisition timestamp.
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
    /// Sequence within the ordered optical capture session.
    pub sequence: u64,
    /// Observation timestamp in shared monotonic device-clock microseconds.
    pub timestamp_us: u64,
    /// Nominal configured sampling interval.
    pub sample_interval_us: u32,
    /// Observation-derived timing uncertainty. Sensor oscillator and optical
    /// conversion delay must be qualified independently on the actual target.
    pub timestamp_uncertainty_us: u32,
    /// Method used to estimate the timestamp.
    pub timestamp_source: TimestampSource,
    /// Normalized optical intensity relative to ADC full scale.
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

/// Failure to configure, acquire, deliver, or retire optical measurements.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum DeviceError {
    /// The requested device or operation is unsupported by the selected profile.
    Unsupported,
    /// The resource is already acquired or an incompatible operation is active.
    Busy,
    /// Native device access or cleanup failed.
    Io,
    /// The device returned invalid data or the requested settings are invalid.
    InvalidData,
    /// The operation or source progress exceeded its allowed deadline.
    Timeout,
    /// The optical sensor reported a signal or supply fault.
    SignalFault,
    /// Continuity cannot be established. Missing extent is unknown.
    Gap,
    /// Sample timing continuity cannot be established.
    Timing,
    /// The consumer rejected ordered optical delivery.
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

/// Retained optical acquisition and retirement errors.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Fault {
    /// First sequence in this session not delivered to the destination.
    /// None when the worker failed without returning its state.
    pub next_sequence: Option<u64>,
    /// Original capture error, when one occurred.
    pub capture: Option<DeviceError>,
    /// Additional retirement error, if cleanup failed.
    pub retirement: Option<DeviceError>,
}

/// Outcome of trying to join an optical acquisition session.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum JoinError {
    /// Cancellation could not establish quiescence; retry with the same handle.
    Pending,
    /// The session retired with a retained capture or cleanup fault.
    Fault(Fault),
}

/// Faults are retained through join even when the sink rejects delivery.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Event {
    /// One optical intensity observation.
    Sample(Sample),
    /// Terminal ordered acquisition failure.
    Failed(Fault),
}

/// Exclusive optical acquisition lifetime. Retire the worker before reopening.
pub trait Session {
    /// Request cancellation and wake acquisition.
    fn request_stop(&mut self) -> Result<(), DeviceError>;
    /// Report whether acquisition has finished.
    fn is_finished(&self) -> bool;
    /// Join acquisition and return any retained fault. Retry on `Pending`.
    fn join(&mut self) -> Result<(), JoinError>;
}

/// Reserved for the canonical device construction and qualification.
pub trait Sealed {}

/// Profile-selected optical sensor.
pub trait Device: Sealed + Sync {
    /// Return the canonical profile ID.
    fn id(&self) -> &'static str;
    /// Start exclusive acquisition and return the session and applied settings.
    /// The sink runs in task context. Rejected delivery terminates capture.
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
