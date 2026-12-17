//! Microduck's walking/standing policy packages, with fixed storage for MCU execution.
//!
//! This is the numerical control path: observations, a selected trained network,
//! action feedback, and joint targets. The app supplies sensors and owns timing.
//! It does not open a servo bus or enable motor torque. See the app README for the
//! supported body profiles, source versions, profiling commands, and remaining
//! hardware qualification.
#![forbid(unsafe_code)]

mod catalog;
mod controller;
mod device;
mod movement;
mod policy;

pub use device::{control_tick, PolicyStep, RobotIo, TickError};

pub use catalog::{
    body_profile, BodyId, BodyProfile, MotorBase, Movement, MovementBinding, PolicyPackage,
    BODY_PROFILES, MICRODUCK_XL330, OPENMD_HD1910, OPENMD_STAND_PACKAGE, OPENMD_WALK_PACKAGE,
    VELSTAND_PACKAGE,
};
pub use controller::{
    build_observation, build_observation_for, Command, Controller, JointState, JointTargets,
    Sensors, HOME_POSITION, JOINT_COUNT, MOUTH_INDEX,
};
pub use movement::{MotionError, MovementController, SWITCH_BLEND_STEPS};
pub use policy::{
    Policy, PolicyModel, WeightCache, ACTION_LEN, MODEL_BYTES, MODEL_FLOATS, MODEL_MACS,
    OBSERVATION_LEN,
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
    /// The previous package had prepared weights, so the replacement package
    /// must prepare its own cache before another step.
    WeightCacheRequired,
}

impl std::fmt::Display for ControlError {
    fn fmt(&self, output: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        output.write_str(match self {
            Self::NonFiniteInput => "non-finite Microduck observation",
            Self::NonFiniteAction => "non-finite Microduck action",
            Self::WeightCacheRequired => "replacement policy package has no prepared weight cache",
        })
    }
}

impl std::error::Error for ControlError {}
