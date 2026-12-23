//! Portable navigation and ordered IMU/GNSS estimation.
#![forbid(unsafe_code)]

mod estimator;
mod fusion;
mod health;

#[cfg(test)]
mod transcript_tests;

pub use estimator::{Estimator, EstimatorIssue, NavState, Solution};
pub use fusion::{
    FusionConfig, FusionHandle, FusionInputs, FusionService, FusionSnapshot, FusionStats,
    GnssInput, ImuInput, PositionReader, SelectedPosition, Submit,
};
pub use health::{HealthService, HealthSnapshot};
pub use sensor_fusion::Config as EstimatorConfig;
