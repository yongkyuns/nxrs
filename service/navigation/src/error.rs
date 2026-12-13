//! Sensor-service failures retain HAL causes and existing I/O errors inline.
use std::{fmt, io};

/// Startup or joined-shutdown failure of an IMU or GNSS service.
///
/// Wrapping a cause does not allocate. An existing I/O error retains its native
/// code and owned source; formatting or dropping that source can do its own work.
#[derive(Debug)]
pub enum SensorError {
    Imu(imu::DeviceError),
    Gnss(gnss::DeviceError),
    Io(io::Error),
    ImuPanicked,
    GnssPanicked,
}

impl SensorError {
    /// Coarse classification for callers that previously inspected `io::Error`.
    /// Match the typed variant when the exact HAL cause matters.
    pub fn kind(&self) -> io::ErrorKind {
        use io::ErrorKind;
        match self {
            Self::Imu(error) => match error {
                imu::DeviceError::Unsupported => ErrorKind::Unsupported,
                imu::DeviceError::Busy | imu::DeviceError::Full => ErrorKind::WouldBlock,
                imu::DeviceError::Timeout => ErrorKind::TimedOut,
                imu::DeviceError::Io => ErrorKind::Other,
                imu::DeviceError::InvalidData => ErrorKind::InvalidData,
            },
            Self::Gnss(error) => match error {
                gnss::DeviceError::Unsupported => ErrorKind::Unsupported,
                gnss::DeviceError::Busy | gnss::DeviceError::Full => ErrorKind::WouldBlock,
                gnss::DeviceError::Timeout => ErrorKind::TimedOut,
                gnss::DeviceError::Io => ErrorKind::Other,
                gnss::DeviceError::InvalidData => ErrorKind::InvalidData,
            },
            Self::Io(error) => error.kind(),
            Self::ImuPanicked | Self::GnssPanicked => ErrorKind::Other,
        }
    }
}

impl From<io::Error> for SensorError {
    fn from(error: io::Error) -> Self {
        Self::Io(error)
    }
}

impl fmt::Display for SensorError {
    fn fmt(&self, output: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Imu(error) => write!(output, "Imu HAL: {error:?}"),
            Self::Gnss(error) => write!(output, "Gnss HAL: {error:?}"),
            Self::Io(error) => error.fmt(output),
            Self::ImuPanicked => output.write_str("imu service panicked"),
            Self::GnssPanicked => output.write_str("gnss service panicked"),
        }
    }
}

impl std::error::Error for SensorError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io(error) => Some(error),
            // HAL errors remain available above; they do not implement Error.
            _ => None,
        }
    }
}
