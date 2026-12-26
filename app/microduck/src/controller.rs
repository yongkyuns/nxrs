//! The walking/standing control path, parameterized by a policy package.
//!
//! The policy observes 14 joints, skipping the mouth. Reference pose, action
//! scaling, action order, and low-pass factors come from the selected package.

use crate::catalog::{PolicyPackage, VELSTAND_PACKAGE};
use crate::{ControlError, Policy, ACTION_LEN, OBSERVATION_LEN};

pub const JOINT_COUNT: usize = 15;
pub const MOUTH_INDEX: usize = 9;

/// Left leg (5), neck/head (4), mouth (1), right leg (5), all radians.
/// Copied from upstream `duck-control/src/model.rs::DEFAULT_POSITION`.
pub const HOME_POSITION: [f32; JOINT_COUNT] = [
    0.0, -0.0873, -0.4579, -0.0049, 0.4530, 0.3491, 0.3491, 0.0, 0.0, 0.0, 0.0, 0.0873, 0.4579,
    0.0049, -0.4530,
];

const MOUTH_CLOSED: f32 = -5.0 * std::f32::consts::PI / 180.0;
const MOUTH_OPEN: f32 = 30.0 * std::f32::consts::PI / 180.0;

/// Joint measurements in the same 15-joint order as [`HOME_POSITION`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct JointState {
    pub position_rad: [f32; JOINT_COUNT],
    pub velocity_rad_s: [f32; JOINT_COUNT],
}

impl Default for JointState {
    fn default() -> Self {
        Self {
            position_rad: HOME_POSITION,
            velocity_rad_s: [0.0; JOINT_COUNT],
        }
    }
}

/// The policy's sensor inputs, expressed in the robot's trunk frame.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Sensors {
    /// Angular velocity in radians/second: x forward, y left, z up.
    pub gyro_rad_s: [f32; 3],
    /// Projected unit gravity; an upright trunk reads `[0, 0, -1]`.
    /// This is an attitude estimate, not raw accelerometer specific force.
    pub gravity: [f32; 3],
    pub joints: JointState,
}

impl Default for Sensors {
    fn default() -> Self {
        Self {
            gyro_rad_s: [0.0; 3],
            gravity: [0.0, 0.0, -1.0],
            joints: JointState::default(),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Command {
    /// Forward/left speed (m/s), yaw rate (rad/s).
    pub velocity: [f32; 3],
    /// Neck pitch, head pitch, head yaw, head roll offsets (radians).
    pub head: [f32; 4],
    /// Body z offset (metres), roll and pitch offsets (radians).
    pub body: [f32; 3],
    /// Direct mouth opening: 0 closed, 1 open. Clamped to this range.
    pub mouth_open: f32,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct JointTargets {
    pub position_rad: [f32; JOINT_COUNT],
    /// Upstream default Dynamixel proportional gain; not an SI-unit stiffness.
    pub gain: u16,
    /// Bit j is set when the upstream ±π actuator clamp limited joint j.
    pub clamped_joints: u16,
}

/// Encode upstream's 61-D observation without allocation.
///
/// `previous_action` is the raw 14-value network output, before action scaling,
/// low-pass filtering, or travel limits. Head targets appear only as commands;
/// adding them to the resulting joint targets again would apply them twice.
pub fn build_observation(
    sensors: &Sensors,
    command: &Command,
    previous_action: &[f32; ACTION_LEN],
) -> [f32; OBSERVATION_LEN] {
    build_observation_for(&VELSTAND_PACKAGE, sensors, command, previous_action)
}

/// Encode the observation using the selected package's observation contract.
pub fn build_observation_for(
    package: &PolicyPackage,
    sensors: &Sensors,
    command: &Command,
    previous_action: &[f32; ACTION_LEN],
) -> [f32; OBSERVATION_LEN] {
    let mut observation = [0.0; OBSERVATION_LEN];
    observation[..3].copy_from_slice(&sensors.gyro_rad_s);
    observation[3..6].copy_from_slice(&sensors.gravity);
    for slot in 0..ACTION_LEN {
        let joint = package.action_joints[slot] as usize;
        observation[6 + slot] =
            sensors.joints.position_rad[joint] - package.reference_position[joint];
        observation[20 + slot] = sensors.joints.velocity_rad_s[joint];
    }
    observation[34..48].copy_from_slice(previous_action);
    observation[48..51].copy_from_slice(&command.velocity);
    observation[51..55].copy_from_slice(&command.head);
    // Body x/y/yaw are unbound in training and remain zero at 55, 56, and 60.
    observation[57..60].copy_from_slice(&command.body);
    observation
}

/// One controller owns its inference storage, raw action history and filter state.
/// Normal steps and reset reuse the storage reserved by the caller at startup.
pub struct Controller {
    package: &'static PolicyPackage,
    policy: Policy,
    previous_action: [f32; ACTION_LEN],
    previous_targets: Option<[f32; JOINT_COUNT]>,
}

impl Controller {
    /// Use the original Microduck XL330 package.
    pub const fn new() -> Self {
        Self::for_package(&VELSTAND_PACKAGE)
    }

    /// Use one policy package for this controller's whole lifetime.
    ///
    /// The package's weights, reference pose, action order and scaling, and
    /// low-pass settings are used together. Change packages by creating a new
    /// controller, not by editing this one part-way through an episode.
    pub const fn for_package(package: &'static PolicyPackage) -> Self {
        Self {
            package,
            policy: Policy::for_model(package.model),
            previous_action: [0.0; ACTION_LEN],
            previous_targets: None,
        }
    }

    /// The settings and weights selected for this controller.
    pub const fn package(&self) -> &'static PolicyPackage {
        self.package
    }

    /// Prepare profiled weight storage before starting the control loop.
    /// Returns the number of weight bytes cached in internal memory.
    pub fn prepare_weights(&mut self) -> Result<usize, os::execution::memory::Error> {
        self.prepare_weight_cache(crate::WeightCache::default())
    }

    /// Select the cache before the first step. Once prepared, later calls reuse
    /// the same cache and return its actual internal-memory use.
    pub fn prepare_weight_cache(
        &mut self,
        cache: crate::WeightCache,
    ) -> Result<usize, os::execution::memory::Error> {
        self.policy.prepare_weights(cache)
    }

    pub(crate) fn has_prepared_weights(&self) -> bool {
        self.policy.has_prepared_weights()
    }

    /// Start the next step as a new control episode, with zero action feedback.
    pub fn reset(&mut self) {
        self.previous_action.fill(0.0);
        self.previous_targets = None;
    }

    /// Most recent policy output before scaling, smoothing and travel limits.
    #[cfg(feature = "probe")]
    pub fn raw_action(&self) -> &[f32; ACTION_LEN] {
        &self.previous_action
    }

    pub fn step(
        &mut self,
        sensors: &Sensors,
        command: &Command,
    ) -> Result<JointTargets, ControlError> {
        let observation =
            build_observation_for(self.package, sensors, command, &self.previous_action);
        let action = self.policy.infer(&observation)?;
        let mut unbounded = self.package.reference_position;
        for (slot, value) in action.iter().enumerate() {
            let joint = self.package.action_joints[slot] as usize;
            unbounded[joint] += self.package.action_scale[slot] * value;
        }
        if let Some(previous) = self.previous_targets {
            for (joint, target) in unbounded.iter_mut().enumerate() {
                if joint == MOUTH_INDEX {
                    continue;
                }
                let alpha = self.package.lowpass[joint];
                *target = alpha * *target + (1.0 - alpha) * previous[joint];
            }
        }
        if !unbounded.iter().all(|value| value.is_finite()) {
            return Err(ControlError::NonFiniteAction);
        }

        // Safety applies travel limits after the controller's low-pass. Keep its
        // pre-limit anchor and raw policy history, as the upstream loop does.
        let mut targets = JointTargets {
            position_rad: unbounded,
            gain: 200,
            clamped_joints: 0,
        };
        for (joint, target) in targets.position_rad.iter_mut().enumerate() {
            let limited = target.clamp(-std::f32::consts::PI, std::f32::consts::PI);
            if limited != *target {
                targets.clamped_joints |= 1 << joint;
            }
            *target = limited;
        }
        let mouth_open = if command.mouth_open.is_finite() {
            command.mouth_open.clamp(0.0, 1.0)
        } else {
            0.0
        };
        targets.position_rad[MOUTH_INDEX] = MOUTH_CLOSED + mouth_open * (MOUTH_OPEN - MOUTH_CLOSED);

        self.previous_action = action;
        self.previous_targets = Some(unbounded);
        Ok(targets)
    }
}

impl Default for Controller {
    fn default() -> Self {
        Self::new()
    }
}
