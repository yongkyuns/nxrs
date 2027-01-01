//! Synchronous peripheral protocols shared by chip drivers and their consumers.
//! No resource construction, scheduling, profile selection or service policy.
#![forbid(unsafe_code)]

/// Battery gauge and external-power observation contract.
pub mod battery;
pub mod camera;

pub mod imu;
pub mod ppg;
pub mod temperature;

pub mod gnss;
