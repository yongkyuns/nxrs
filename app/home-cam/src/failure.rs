//! Product orchestration adds stage names while retaining the original errors.
use std::{fmt, io};

#[derive(Debug)]
pub(crate) enum Failure {
    Camera(&'static str, camera::DeviceError),
    Product(&'static str, home_cam::Error),
    Startup(&'static str, home_cam::startup::Error),
    Detection(&'static str, detection_service::Error),
    Settings(&'static str, settings::Error),
    NetworkProfile(&'static str, home_cam::network::Error),
    Connectivity(&'static str, connectivity::Error),
    Wifi(&'static str, wifi::Error),
    Boot(&'static str, boot::DeviceError),
    Watchdog(&'static str, watchdog::DeviceError),
    Io(&'static str, io::Error),
    State(&'static str),
}

impl fmt::Display for Failure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // The borrowed formatter dispatch occurs only at reporting time.
        let (stage, cause): (&str, &dyn fmt::Debug) = match self {
            Self::Camera(stage, error) => (stage, error),
            Self::Product(stage, error) => (stage, error),
            Self::Startup(stage, error) => (stage, error),
            Self::Detection(stage, error) => (stage, error),
            Self::Settings(stage, error) => (stage, error),
            Self::NetworkProfile(stage, error) => (stage, error),
            Self::Connectivity(stage, error) => (stage, error),
            Self::Wifi(stage, error) => (stage, error),
            Self::Boot(stage, error) => (stage, error),
            Self::Watchdog(stage, error) => (stage, error),
            Self::Io(stage, error) => (stage, error),
            Self::State(stage) => return f.write_str(stage),
        };
        write!(f, "{stage} {cause:?}")
    }
}
