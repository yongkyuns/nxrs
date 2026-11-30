//! Runtime failures retain their causes without allocating diagnostic strings.
use navigation::observations::SensorFault;
use std::{fmt, io};

#[derive(Debug)]
pub(super) enum Error {
    Io(io::Error),
    WatchdogArm(watchdog::DeviceError),
    WatchdogFeed(watchdog::DeviceError),
    WatchdogDisarm(watchdog::DeviceError),
    ShutdownIncomplete,
    SensorStart(SensorFault),
    SensorStop(SensorFault),
    SensorsUnavailable,
    InboxClosed,
    ClockStop(time_sync::Error),
    TouchStop(touch::Error),
    TouchJoin(touch::Error),
    CommunicationsStop(io::Error),
    SettingsSave(settings::Error),
}

impl From<io::Error> for Error {
    fn from(error: io::Error) -> Self {
        Self::Io(error)
    }
}

impl fmt::Display for Error {
    fn fmt(&self, output: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(error) => error.fmt(output),
            Self::WatchdogArm(error) => write!(output, "arm tracker watchdog: {error:?}"),
            Self::WatchdogFeed(error) => write!(output, "feed tracker watchdog: {error:?}"),
            Self::WatchdogDisarm(error) => write!(output, "disarm tracker watchdog: {error:?}"),
            Self::ShutdownIncomplete => output.write_str("tracker shutdown incomplete"),
            Self::SensorStart(error) => write!(output, "open required sensor: {error:?}"),
            Self::SensorStop(error) => write!(output, "stop sensor acquisition: {error:?}"),
            Self::SensorsUnavailable => {
                output.write_str("sensor acquisition failed or an IMU never reported")
            }
            Self::InboxClosed => output.write_str("tracker event inbox closed"),
            Self::ClockStop(error) => write!(output, "stop clock correction: {error:?}"),
            Self::TouchStop(error) => write!(output, "stop touch: {error:?}"),
            Self::TouchJoin(error) => write!(output, "join touch: {error:?}"),
            Self::CommunicationsStop(error) => write!(output, "stop communications: {error}"),
            Self::SettingsSave(error) => write!(output, "save tracker settings: {error:?}"),
        }
    }
}

impl std::error::Error for Error {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io(error) | Self::CommunicationsStop(error) => Some(error),
            // The HAL/service causes do not implement std::error::Error.
            // Those causes remain available in their typed variants above.
            _ => None,
        }
    }
}
