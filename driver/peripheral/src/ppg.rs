//! Synchronous optical FIFO acquisition in task context.

/// Failures of synchronous optical acquisition.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Error {
    /// The requested optical mode or operation is unsupported.
    Unsupported,
    /// The sensor is not ready for the requested operation.
    NotReady,
    /// Optical acquisition exceeded its expected progress deadline.
    Timeout,
    /// Sensor register or bus access failed.
    Io,
    /// The sensor reported invalid FIFO data or configuration.
    InvalidData,
    /// The sensor reported a hardware or optical signal fault.
    SignalFault,
    /// Loss is detected, but the number of missing optical samples is unknown.
    Gap,
    /// The sensor observations cannot establish sample timing continuity.
    Timing,
}

/// Resolved optical capture timing and delivery requirements.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct AppliedConfig {
    /// Nominal sampling interval derived from the selected sensor clock.
    pub sample_interval_us: u32,
    /// Maximum normal interval between FIFO watermark notifications.
    pub delivery_interval_us: u32,
}

/// Optical measurements in the supplied output are ordered. No hardware tag
/// or sensor-clock unit crosses this boundary.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Drain {
    /// Number of normalized optical samples written to the output buffer.
    pub samples: usize,
    /// More FIFO data was present at the time of this snapshot.
    pub remaining: bool,
    /// Index of the last optical sample at or before the FIFO watermark,
    /// when the snapshot contains it. Only apply to the first drain after
    /// a verified watermark edge, never to an arbitrary periodic wake.
    pub watermark_sample: Option<usize>,
    /// Bracket of the FIFO observation on the supplied device clock.
    pub observed_before_us: u64,
    /// Monotonic device-clock observation after inspecting the FIFO, in microseconds.
    pub observed_after_us: u64,
}

/// Register and resource operations only. The HAL owns reset waits, IRQs,
/// capture-time mapping, sample delivery and joined retirement.
pub trait Ppg {
    /// Chip-specific optical configuration selected by the board binding.
    type Settings: Copy;

    /// Minimum hardware settling time following a reset, in microseconds.
    const RESET_DELAY_US: u32;

    /// Issue a reset command. The caller waits for the specified settling time.
    fn reset(&mut self) -> Result<(), Error>;
    /// Apply the selected optical configuration and report actual sampling and delivery
    /// settings.
    fn configure(&mut self, settings: Self::Settings) -> Result<AppliedConfig, Error>;
    /// Enable optical capture using the applied settings.
    fn start(&mut self) -> Result<(), Error>;

    /// Fill caller-owned normalized intensity values, relative to full scale.
    /// On an error discard the entire returned buffer. A detected loss ends
    /// this acquisition lifetime; no sample count is invented.
    fn read_fifo(
        &mut self,
        now_us: impl FnMut() -> u64,
        output: &mut [f32],
    ) -> Result<Drain, Error>;

    /// Disable optical acquisition and its sensor-side interrupt output.
    fn stop(&mut self) -> Result<(), Error>;
}
