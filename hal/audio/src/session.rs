use crate::{Capture, DeviceError, Frame, SAMPLES_PER_BLOCK};
use std::time::{Duration, Instant};

pub(crate) const DEFAULT_BUFFER_COUNT: usize = 2;
pub(crate) const STOP_TIMEOUT: Duration = Duration::from_millis(250);

/// The native signed little-endian PCM layout. The public capture block stays
/// mono PCM16 independently of the lower half's channel count and width.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum InputFormat {
    Mono16,
    Stereo32Left,
    Stereo32Right,
}

impl InputFormat {
    pub(crate) fn from_profile(format: &str, slot: Option<&str>) -> Result<Self, DeviceError> {
        match (format, slot) {
            ("mono-pcm16", None) => Ok(Self::Mono16),
            ("stereo-pcm32", Some("left")) => Ok(Self::Stereo32Left),
            ("stereo-pcm32", Some("right")) => Ok(Self::Stereo32Right),
            _ => Err(DeviceError::Unsupported),
        }
    }

    pub(crate) const fn native(self) -> (u8, u8, u16) {
        let (channels, bits) = match self {
            Self::Mono16 => (1, 16),
            Self::Stereo32Left | Self::Stereo32Right => (2, 32),
        };
        let bytes = SAMPLES_PER_BLOCK * channels as usize * (bits as usize / 8);
        (channels, bits, bytes as u16)
    }

    pub(crate) fn decode(
        self,
        bytes: &[u8],
        samples: &mut [i16; SAMPLES_PER_BLOCK],
    ) -> Result<(), DeviceError> {
        if bytes.len() != usize::from(self.native().2) {
            return Err(DeviceError::InvalidData);
        }
        match self {
            Self::Mono16 => {
                for (sample, &pcm) in samples.iter_mut().zip(bytes.as_chunks::<2>().0) {
                    *sample = i16::from_le_bytes(pcm);
                }
            }
            // Native I²S has two 32-bit slots, with PCM in the high 16 bits.
            Self::Stereo32Left | Self::Stereo32Right => {
                let high = if self == Self::Stereo32Left { 2 } else { 6 };
                for (sample, slots) in samples.iter_mut().zip(bytes.as_chunks::<8>().0) {
                    *sample = i16::from_le_bytes([slots[high], slots[high + 1]]);
                }
            }
        }
        Ok(())
    }
}

// One execution owner performs all source operations.
pub(crate) trait Source {
    fn start(&mut self) -> Result<usize, DeviceError>;
    fn submit(&mut self, index: usize) -> Result<(), DeviceError>;
    fn completed(&mut self, until: Instant) -> Result<usize, DeviceError>;
    fn read_samples(
        &self,
        index: usize,
        samples: &mut [i16; SAMPLES_PER_BLOCK],
    ) -> Result<(), DeviceError>;

    // Busy leaves all unfinished resources owned by the source.
    fn retire(&mut self) -> Result<(), DeviceError>;
    fn retain_for_retry(self);
}

pub(crate) struct Session<S: Source> {
    source: Option<S>,
    next_sample: u64,
    retiring: bool,
    fault: Option<DeviceError>,
}

impl<S: Source> Session<S> {
    pub(crate) fn open(source: S) -> Result<Self, DeviceError> {
        let mut session = Self {
            source: Some(source),
            next_sample: 0,
            retiring: false,
            fault: None,
        };
        let source = session
            .source
            .as_mut()
            .expect("new session owns its source");
        let buffer_count = source.start()?;
        for index in 0..buffer_count {
            source.submit(index)?;
        }
        Ok(session)
    }

    fn read_block(
        &mut self,
        until: Instant,
        samples: &mut [i16; SAMPLES_PER_BLOCK],
    ) -> Result<Frame, DeviceError> {
        let source = self.source.as_mut().ok_or(DeviceError::Closed)?;
        let index = source.completed(until)?;
        let observed_at = Instant::now();
        source.read_samples(index, samples)?;
        source.submit(index)?;
        let first_sample = self.next_sample;
        self.next_sample = self
            .next_sample
            .checked_add(SAMPLES_PER_BLOCK as u64)
            .ok_or(DeviceError::InvalidData)?;
        Ok(Frame {
            first_sample,
            observed_at,
        })
    }
}

impl<S: Source> Capture for Session<S> {
    fn read(
        &mut self,
        until: Instant,
        samples: &mut [i16; SAMPLES_PER_BLOCK],
    ) -> Result<Frame, DeviceError> {
        if self.retiring {
            return Err(DeviceError::Closed);
        }
        if let Some(fault) = self.fault {
            return Err(fault);
        }

        let result = self.read_block(until, samples);
        if let Err(error) = result {
            if error != DeviceError::Timeout {
                self.fault = Some(error);
            }
        }
        result
    }

    fn stop(&mut self, until: Instant) -> Result<(), DeviceError> {
        self.retiring = true;
        let Some(source) = self.source.as_mut() else {
            return Ok(());
        };

        loop {
            match source.retire() {
                Ok(()) => {
                    self.source = None;
                    return Ok(());
                }
                Err(DeviceError::Busy) => {
                    let remaining = until.saturating_duration_since(Instant::now());
                    if remaining.is_zero() {
                        return Err(DeviceError::Timeout);
                    }
                    std::thread::sleep(remaining.min(Duration::from_millis(1)));
                }
                Err(error) => return Err(error),
            }
        }
    }
}

impl<S: Source> Drop for Session<S> {
    fn drop(&mut self) {
        // Ordinary capture uses the same retirement operation as explicit stop.
        // An earlier explicit stop already spent its budget.
        if self.source.is_some() && !self.retiring {
            let _ = self.stop(Instant::now() + STOP_TIMEOUT);
        }
        if let Some(source) = self.source.take() {
            source.retain_for_retry();
        }
    }
}

#[cfg(test)]
mod tests;
