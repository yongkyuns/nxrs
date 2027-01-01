//! Estimate position, velocity, and orientation from timestamped sensor
//! observations.
//!
//! The default `fusion` feature provides a synchronous estimator and a
//! fusion service for one or two independent IMU inputs and GNSS. Supply
//! sensor observations through its bounded input endpoints. Consumers read
//! published estimates or snapshots. Keep sensor acquisition and timestamp
//! generation in their respective HALs.
//!
//! The `telemetry` feature supplies optional navigation wire encoding and
//! bounded delivery. The `ble` feature adds sensor export and peer
//! communication. The application owns connection and recording policy.
#![forbid(unsafe_code)]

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
