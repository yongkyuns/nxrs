//! Runtime failures retain their causes without allocating diagnostic strings.
use navigation::observations::SensorFault;
use std::{fmt, io};

#[derive(Debug)]
pub(super) enum Error {
    Io(io::Error),
    Fusion(io::Error),
    Capture(navigation::telemetry::CaptureSetupError),
    Battery(battery::Error),
    Boot(boot::DeviceError),
    UpdateWifi(wifi::Error),
    WatchdogArm(watchdog::DeviceError),
    WatchdogFeed(watchdog::DeviceError),
    WatchdogDisarm(watchdog::DeviceError),
    ShutdownIncomplete,
    SensorStart(SensorFault),
    SensorStop(SensorFault),
    SensorsUnavailable,
    InboxClosed,
    ClockStop(time::Error),
    TouchStop(touch::Error),
    TouchJoin(touch::Error),
    CommunicationsStop(CommunicationsError),
    SettingsSave(settings::Error),
    PairingSettings(PairingError),
    AlreadyRunning,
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
            Self::Fusion(error) => write!(output, "navigation filter: {error}"),
            Self::Capture(error) => error.fmt(output),
            Self::Battery(error) => write!(output, "battery status: {error:?}"),
            Self::Boot(error) => write!(output, "firmware update boot control: {error:?}"),
            Self::UpdateWifi(error) => {
                write!(output, "firmware update radio quiescence: {error:?}")
            }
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
            Self::PairingSettings(PairingError::Store(error)) => {
                write!(output, "tracker pairing storage: {error:?}")
            }
            Self::PairingSettings(PairingError::Entropy(error)) => {
                write!(output, "tracker pairing entropy: {error:?}")
            }
            Self::AlreadyRunning => output.write_str("motion tracker already running"),
        }
    }
}

impl std::error::Error for Error {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io(error) => Some(error),
            Self::Fusion(error) => Some(error),
            Self::Capture(error) => Some(error),
            Self::CommunicationsStop(error) => Some(error),
            // The HAL/service causes do not implement std::error::Error.
            // Those causes remain available in their typed variants above.
            _ => None,
        }
    }
}

/// The pairing record keeps storage and entropy failures distinct.
#[derive(Debug)]
pub(super) enum PairingError {
    Store(settings::Error),
    Entropy(tls::Error),
}

/// Communications failures keep their causes without allocating another error.
#[derive(Debug)]
pub(super) enum CommunicationsError {
    Io(io::Error),
    Tls(tls::Error),
    Pairing(connectivity::ble::PairingError),
    Connectivity(connectivity::Error),
    Priority(execution::Error),
    InvalidInterval(&'static str),
    ReaderInUse,
    TlsUnavailable(&'static str),
    Panicked,
}

impl From<io::Error> for CommunicationsError {
    fn from(error: io::Error) -> Self {
        Self::Io(error)
    }
}

impl From<io::ErrorKind> for CommunicationsError {
    fn from(error: io::ErrorKind) -> Self {
        Self::Io(error.into())
    }
}

impl From<tls::Error> for CommunicationsError {
    fn from(error: tls::Error) -> Self {
        Self::Tls(error)
    }
}

impl fmt::Display for CommunicationsError {
    fn fmt(&self, output: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(error) => error.fmt(output),
            Self::Tls(error) => write!(output, "TLS: {error:?}"),
            Self::Pairing(error) => error.fmt(output),
            Self::Connectivity(error) => error.fmt(output),
            Self::Priority(error) => write!(output, "telemetry links priority: {error:?}"),
            Self::InvalidInterval(name) => {
                write!(
                    output,
                    "{name} must be greater than zero and at most one day"
                )
            }
            Self::ReaderInUse => output.write_str("communications reader is in use"),
            Self::TlsUnavailable(name) => write!(output, "{name} TLS is unavailable"),
            Self::Panicked => output.write_str("telemetry links task panicked"),
        }
    }
}

impl std::error::Error for CommunicationsError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io(error) => Some(error),
            Self::Pairing(error) => Some(error),
            Self::Connectivity(error) => Some(error),
            // TLS and execution causes remain typed, but do not implement Error.
            _ => None,
        }
    }
}
