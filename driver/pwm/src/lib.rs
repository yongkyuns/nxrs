//! Single-channel PWM through a NuttX timer endpoint.
//!
//! On NuttX, `Output::open` establishes stopped output before returning.
//! Configure a nonzero frequency and a 16-bit duty value. Actual waveform
//! timing depends on the native timer. Explicitly disable output before
//! releasing ownership when the final state matters.
#![deny(unsafe_code)]

/// PWM endpoint or native driver failure.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Error {
    /// The requested operation is unsupported, such as duty updates before configuration.
    Unsupported,
    /// Native PWM access failed.
    Io,
}

impl embedded_hal::pwm::Error for Error {
    fn kind(&self) -> embedded_hal::pwm::ErrorKind {
        embedded_hal::pwm::ErrorKind::Other
    }
}

#[cfg(target_os = "nuttx")]
mod platform;
#[cfg(target_os = "nuttx")]
pub use platform::nuttx::Output;

#[cfg(all(test, unix))]
#[allow(unsafe_code)]
mod test_support;
