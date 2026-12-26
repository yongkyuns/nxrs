//! Synchronous optical FIFO acquisition in task context.

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Error {
    Unsupported,
    NotReady,
    Timeout,
    Io,
    InvalidData,
    SignalFault,
    /// Loss is detected, but the number of missing optical samples is unknown.
    Gap,
    Timing,
}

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
    pub samples: usize,
    /// More FIFO data was present at the time of this snapshot.
    pub remaining: bool,
    /// Index of the last optical sample at or before the FIFO watermark,
    /// when the snapshot contains it. Only apply to the first drain after
    /// a verified watermark edge, never to an arbitrary periodic wake.
    pub watermark_sample: Option<usize>,
    /// Bracket of the FIFO observation on the supplied device clock.
    pub observed_before_us: u64,
    pub observed_after_us: u64,
}

/// Register and resource operations only. The HAL owns reset waits, IRQs,
/// capture-time mapping, sample delivery and joined retirement.
pub trait Ppg {
    type Settings: Copy;

    const RESET_DELAY_US: u32;

    fn reset(&mut self) -> Result<(), Error>;
    fn configure(&mut self, settings: Self::Settings) -> Result<AppliedConfig, Error>;
    fn start(&mut self) -> Result<(), Error>;

    /// Fill caller-owned normalized intensity values, relative to full scale.
    /// On an error discard the entire returned buffer. A detected loss ends
    /// this acquisition lifetime; no sample count is invented.
    fn read_fifo(
        &mut self,
        now_us: impl FnMut() -> u64,
        output: &mut [f32],
    ) -> Result<Drain, Error>;

    fn stop(&mut self) -> Result<(), Error>;
}
