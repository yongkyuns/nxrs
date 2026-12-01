//! Exercise the Motion Tracker controller with synthetic UTC observations.
#![cfg(feature = "controller")]

#[path = "../../../../app/motion-tracker/src/clock/controller/mod.rs"]
mod controller;

pub use controller::{
    Controller, Epoch, Error, InitialSeed, InitialTime, Observation, Policy, Source, State, Status,
};
