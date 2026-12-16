//! Microduck's default walking/standing policy, with fixed storage for MCU execution.
//!
//! This is the numerical control path: observations, the trained `velstand` network,
//! action feedback, and joint targets. The app supplies sensors and owns timing.
//! It does not open a servo bus or enable motor torque. See the app README for the
//! source versions, scope, profiling commands, and remaining hardware qualification.
#![forbid(unsafe_code)]

mod controller;
mod device;
mod policy;

pub use device::{control_tick, RobotIo, TickError};

pub use controller::{
    build_observation, Command, Controller, JointState, JointTargets, Sensors, HOME_POSITION,
    JOINT_COUNT, MOUTH_INDEX,
};
pub use policy::{
    Policy, WeightCache, ACTION_LEN, MODEL_BYTES, MODEL_FLOATS, MODEL_MACS, OBSERVATION_LEN,
};

/// The upstream gait was trained and is run at 50 Hz: one control step every 20 ms.
pub const CONTROL_HZ: u32 = 50;

/// A rejected step produces no new targets and does not advance controller history.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ControlError {
    /// At least one value observed by the network was NaN or infinite.
    NonFiniteInput,
    /// Inference or target construction produced NaN or infinity.
    NonFiniteAction,
}

impl std::fmt::Display for ControlError {
    fn fmt(&self, output: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        output.write_str(match self {
            Self::NonFiniteInput => "non-finite Microduck observation",
            Self::NonFiniteAction => "non-finite Microduck action",
        })
    }
}

impl std::error::Error for ControlError {}
