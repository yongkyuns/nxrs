//! Portable navigation observations, estimation and optional delivery.
#![forbid(unsafe_code)]

pub mod aiding;
pub mod observations;
#[cfg(feature = "telemetry")]
pub mod telemetry;

#[cfg(feature = "fusion")]
mod estimator;
#[cfg(feature = "fusion")]
mod fusion;

#[cfg(all(test, feature = "fusion"))]
mod transcript_tests;

#[cfg(feature = "fusion")]
pub use estimator::{Estimator, EstimatorIssue, NavState, Solution};
#[cfg(feature = "fusion")]
pub use fusion::{
    FusionConfig, FusionHandle, FusionInputs, FusionService, FusionSnapshot, FusionStats,
    GnssInput, ImuInput, PositionReader, SelectedPosition, Submit,
};
#[cfg(feature = "fusion")]
pub use sensor_fusion::Config as EstimatorConfig;
