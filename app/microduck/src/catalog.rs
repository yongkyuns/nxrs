//! Policy packages and the body/motor-base pairs this build accepts.
//!
//! The tables are part of the firmware. A requested body, motor base and
//! movement either has an entry here or it is unsupported; equal observation and
//! action lengths are not evidence that two devices can share a policy.

use crate::controller::{HOME_POSITION, JOINT_COUNT};
use crate::policy::{PolicyModel, ACTION_LEN};

const ACTION_JOINTS: [u8; ACTION_LEN] = [0, 1, 2, 3, 4, 5, 6, 7, 8, 10, 11, 12, 13, 14];

/// Settings that travel with one set of trained weights.
///
/// All target angles are in radians in the shared 15-joint order: five joints on
/// each leg, then the neck, three head joints, and the mouth. A package's sensor
/// and command layout matches [`crate::build_observation`]. The low-pass value is
/// applied to each joint as `alpha * new + (1 - alpha) * previous`; one disables
/// the filter. The low-pass never filters the mouth; its target comes from the
/// command. Packages are fixed by this crate so the weights and their settings
/// cannot be mixed.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PolicyPackage {
    /// Name used in diagnostics and the package metadata files.
    pub(crate) name: &'static str,
    /// Compiled weights used by this package.
    pub(crate) model: PolicyModel,
    /// Joint angles for which the trained observation and action offsets are zero.
    pub(crate) reference_position: [f32; JOINT_COUNT],
    /// Joint index for each of the 14 action slots, in training order.
    pub(crate) action_joints: [u8; ACTION_LEN],
    /// Multiplier for each model output before adding it to the reference position.
    pub(crate) action_scale: [f32; ACTION_LEN],
    /// Target smoothing factor for every joint; one means no filtering.
    pub(crate) lowpass: [f32; JOINT_COUNT],
    /// Rate at which this package was trained and must be run.
    pub(crate) control_hz: u32,
}

impl PolicyPackage {
    /// Name used in diagnostics and the package metadata files.
    pub const fn name(&self) -> &'static str {
        self.name
    }

    /// Compiled weights used by this package.
    pub const fn model(&self) -> PolicyModel {
        self.model
    }

    /// Joint angles for which the trained observation and action offsets are zero.
    pub const fn reference_position(&self) -> [f32; JOINT_COUNT] {
        self.reference_position
    }

    /// Joint index for each of the 14 action slots, in training order.
    pub const fn action_joints(&self) -> [u8; ACTION_LEN] {
        self.action_joints
    }

    /// Multiplier for each model output before adding it to the reference position.
    pub const fn action_scale(&self) -> [f32; ACTION_LEN] {
        self.action_scale
    }

    /// Target smoothing factor for every joint; one means no filtering.
    pub const fn lowpass(&self) -> [f32; JOINT_COUNT] {
        self.lowpass
    }

    /// Rate at which this package was trained and must be run.
    pub const fn control_hz(&self) -> u32 {
        self.control_hz
    }
}

const VELSTAND_ACTION_SCALE: [f32; ACTION_LEN] = [0.9; ACTION_LEN];
const VELSTAND_LOWPASS: [f32; JOINT_COUNT] = [
    0.7, 0.7, 0.7, 0.7, 0.7, 0.5, 0.5, 0.5, 0.5, 1.0, 0.7, 0.7, 0.7, 0.7, 0.7,
];

/// The upstream Microduck `velstand` package, which serves both standing and walking.
pub static VELSTAND_PACKAGE: PolicyPackage = PolicyPackage {
    name: "microduck-velstand-v10",
    model: PolicyModel::Velstand,
    reference_position: HOME_POSITION,
    action_joints: ACTION_JOINTS,
    action_scale: VELSTAND_ACTION_SCALE,
    lowpass: VELSTAND_LOWPASS,
    control_hz: crate::CONTROL_HZ,
};

const OPENMD_HOME_POSITION: [f32; JOINT_COUNT] = [
    0.0,
    -0.087_266_46,
    -0.457924,
    0.0,
    0.452984,
    0.349_065_84,
    0.349_065_84,
    0.0,
    0.0,
    0.0,
    0.0,
    0.087_266_46,
    0.457924,
    0.0,
    -0.452984,
];

/// OpenMD's walking package at the pinned training settings.
///
/// The training task uses an action scale of 1.0 and no output low-pass. The
/// separately published deployment JSON uses different values and is not this
/// package's control contract.
pub static OPENMD_WALK_PACKAGE: PolicyPackage = PolicyPackage {
    name: "openmd-walk-20261028",
    model: PolicyModel::OpenMdWalk,
    reference_position: OPENMD_HOME_POSITION,
    action_joints: ACTION_JOINTS,
    action_scale: [1.0; ACTION_LEN],
    lowpass: [1.0; JOINT_COUNT],
    control_hz: crate::CONTROL_HZ,
};

/// OpenMD's standing package at the pinned training settings.
pub static OPENMD_STAND_PACKAGE: PolicyPackage = PolicyPackage {
    name: "openmd-stand-20261028",
    model: PolicyModel::OpenMdStand,
    reference_position: OPENMD_HOME_POSITION,
    action_joints: ACTION_JOINTS,
    action_scale: [1.0; ACTION_LEN],
    lowpass: [1.0; JOINT_COUNT],
    control_hz: crate::CONTROL_HZ,
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum BodyId {
    Microduck,
    OpenMd,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum MotorBase {
    DynamixelXl330,
    FeetechHd1910,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Movement {
    Walk,
    Stand,
}

/// A body and motor-base pair accepted by this build, with its movement packages.
///
/// Joint direction, encoder zero and actuator gains stay with the hardware
/// adapter that produces [`crate::Sensors`] and consumes [`crate::JointTargets`].
pub struct BodyProfile {
    pub body: BodyId,
    pub motor_base: MotorBase,
    pub movements: &'static [MovementBinding],
}

pub struct MovementBinding {
    pub movement: Movement,
    pub package: &'static PolicyPackage,
}

impl BodyProfile {
    /// Return the requested package when the catalog admits it for this body,
    /// motor base, and movement. A custom profile can restrict that selection.
    pub fn package(&self, movement: Movement) -> Option<&'static PolicyPackage> {
        let selected = self
            .movements
            .iter()
            .find(|binding| binding.movement == movement)?
            .package;
        let registered = body_profile(self.body, self.motor_base)?;
        registered
            .movements
            .iter()
            .any(|binding| binding.movement == movement && std::ptr::eq(binding.package, selected))
            .then_some(selected)
    }
}

static MICRODUCK_MOVEMENTS: [MovementBinding; 2] = [
    MovementBinding {
        movement: Movement::Walk,
        package: &VELSTAND_PACKAGE,
    },
    MovementBinding {
        movement: Movement::Stand,
        package: &VELSTAND_PACKAGE,
    },
];

static OPENMD_MOVEMENTS: [MovementBinding; 2] = [
    MovementBinding {
        movement: Movement::Walk,
        package: &OPENMD_WALK_PACKAGE,
    },
    MovementBinding {
        movement: Movement::Stand,
        package: &OPENMD_STAND_PACKAGE,
    },
];

/// Microduck with its original XL330 buses and `velstand` package.
pub static MICRODUCK_XL330: BodyProfile = BodyProfile {
    body: BodyId::Microduck,
    motor_base: MotorBase::DynamixelXl330,
    movements: &MICRODUCK_MOVEMENTS,
};

/// OpenMD with HD-1910 buses and its separate walking and standing packages.
pub static OPENMD_HD1910: BodyProfile = BodyProfile {
    body: BodyId::OpenMd,
    motor_base: MotorBase::FeetechHd1910,
    movements: &OPENMD_MOVEMENTS,
};

/// The body/motor-base profiles declared by this build.
pub static BODY_PROFILES: &[&BodyProfile] = &[&MICRODUCK_XL330, &OPENMD_HD1910];

/// Look up an explicitly declared body and motor base.
pub fn body_profile(body: BodyId, motor_base: MotorBase) -> Option<&'static BodyProfile> {
    BODY_PROFILES
        .iter()
        .copied()
        .find(|profile| profile.body == body && profile.motor_base == motor_base)
}
