//! Change the active movement at a controller boundary without carrying state
//! from one policy package into another.

use crate::catalog::{BodyProfile, Movement};
use crate::{Command, ControlError, Controller, JointTargets, Sensors, JOINT_COUNT};

/// Number of outputs that blend from the measured pose after a package change.
///
/// Their fractions are `0`, `1 / SWITCH_BLEND_STEPS`, ..., `(N - 1) / N`. The
/// first output therefore holds the measured pose; the output after these `N`
/// outputs uses the new target directly.
///
/// This is an initial, fixed value for bench tests. It is not a qualified
/// physical stopping distance.
pub const SWITCH_BLEND_STEPS: u8 = 4;
const _: () = assert!(SWITCH_BLEND_STEPS > 0);

#[derive(Clone, Copy)]
struct SwitchBlend {
    from: [f32; JOINT_COUNT],
    steps_left: u8,
}

impl SwitchBlend {
    fn from_sensors(sensors: &Sensors) -> Result<Self, MotionError> {
        if !sensors
            .joints
            .position_rad
            .iter()
            .all(|value| value.is_finite())
        {
            return Err(MotionError::NonFiniteState);
        }
        let mut from = sensors.joints.position_rad;
        for value in &mut from {
            *value = value.clamp(-std::f32::consts::PI, std::f32::consts::PI);
        }
        Ok(Self {
            from,
            steps_left: SWITCH_BLEND_STEPS,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::catalog::OPENMD_HD1910;

    #[test]
    fn a_package_change_does_not_silently_drop_a_weight_cache() {
        let sensors = Sensors::default();
        let command = Command::default();
        let mut controller =
            MovementController::new(&OPENMD_HD1910, Movement::Walk, &sensors).unwrap();
        controller.weight_cache_required = true;
        controller.select(Movement::Stand, &sensors).unwrap();
        assert_eq!(
            controller.step(&sensors, &command),
            Err(ControlError::WeightCacheRequired)
        );
        assert_eq!(controller.movement(), Movement::Stand);
        // On a host without split heap, preparation returns zero bytes and
        // creates no cache; it must not clear the requirement.
        assert_eq!(controller.prepare_weights().unwrap(), 0);
        assert_eq!(
            controller.step(&sensors, &command),
            Err(ControlError::WeightCacheRequired)
        );

        // Another package change must not clear the requirement either.
        controller.select(Movement::Walk, &sensors).unwrap();
        assert_eq!(
            controller.step(&sensors, &command),
            Err(ControlError::WeightCacheRequired)
        );
    }
}

/// A movement selection was rejected before it could become active.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum MotionError {
    /// The body and motor-base profile has no policy for this movement.
    UnsupportedMovement {
        body: crate::catalog::BodyId,
        motor_base: crate::catalog::MotorBase,
        movement: Movement,
    },
    /// The measured pose needed to start the blend was not finite.
    NonFiniteState,
}

impl std::fmt::Display for MotionError {
    fn fmt(&self, output: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::UnsupportedMovement {
                body,
                motor_base,
                movement,
            } => write!(
                output,
                "no {movement:?} policy for {body:?} with {motor_base:?}"
            ),
            Self::NonFiniteState => output.write_str("joint position is not finite"),
        }
    }
}

impl std::error::Error for MotionError {}

/// A body profile with exactly one active movement controller.
///
/// Call [`Self::select`] between control ticks, after the robot is held at rest.
/// This type validates the body/motor-base/movement entry and resets all policy
/// state, but it cannot stop a moving robot or decide when holding is safe. A
/// caller that uses weight caches must prepare them again after a package change.
pub struct MovementController {
    body: &'static BodyProfile,
    movement: Movement,
    controller: Controller,
    switch_blend: Option<SwitchBlend>,
    weight_cache_required: bool,
}

impl MovementController {
    /// Start a movement from the measured joint pose.
    ///
    /// The first call to [`Self::step`] holds that pose. The next outputs blend
    /// to the new package's target as described by [`SWITCH_BLEND_STEPS`].
    pub fn new(
        body: &'static BodyProfile,
        movement: Movement,
        sensors: &Sensors,
    ) -> Result<Self, MotionError> {
        let package = body
            .package(movement)
            .ok_or(MotionError::UnsupportedMovement {
                body: body.body,
                motor_base: body.motor_base,
                movement,
            })?;
        let switch_blend = SwitchBlend::from_sensors(sensors)?;
        Ok(Self {
            body,
            movement,
            controller: Controller::for_package(package),
            switch_blend: Some(switch_blend),
            weight_cache_required: false,
        })
    }

    /// The fixed body and motor-base profile used for movement lookup.
    pub fn body(&self) -> &'static BodyProfile {
        self.body
    }

    /// The label of the movement currently in use.
    pub fn movement(&self) -> Movement {
        self.movement
    }

    /// The package currently supplying the controller.
    pub fn package(&self) -> &'static crate::catalog::PolicyPackage {
        self.controller.package()
    }

    /// Prepare weight storage for the active package before starting the loop.
    pub fn prepare_weights(&mut self) -> Result<usize, os::execution::memory::Error> {
        let internal = self.controller.prepare_weights()?;
        if self.controller.has_prepared_weights() {
            self.weight_cache_required = false;
        }
        Ok(internal)
    }

    /// Select the cache for the active package. A package change creates a new
    /// controller, so prepare its cache again after [`Self::select`]. While a
    /// replacement cache is required, [`Self::step`] returns
    /// [`ControlError::WeightCacheRequired`].
    pub fn prepare_weight_cache(
        &mut self,
        cache: crate::WeightCache,
    ) -> Result<usize, os::execution::memory::Error> {
        let internal = self.controller.prepare_weight_cache(cache)?;
        if self.controller.has_prepared_weights() {
            self.weight_cache_required = false;
        }
        Ok(internal)
    }

    /// Select a movement for this body before the next step.
    ///
    /// The lookup and measured-position checks happen before active state
    /// changes. A rejected selection leaves the current movement untouched.
    /// Selecting a different package clears all action and filter history and
    /// starts a new blend from the measured joint pose. If the old package had
    /// a weight cache, the replacement must prepare one before [`Self::step`]
    /// can succeed. Selecting another movement that maps to the same package
    /// keeps the current controller.
    ///
    /// The caller must already be holding the robot. This method does not check
    /// measured velocity or command values, and only the caller can guarantee
    /// that it is outside a control tick.
    pub fn select(&mut self, movement: Movement, sensors: &Sensors) -> Result<(), MotionError> {
        let package = self
            .body
            .package(movement)
            .ok_or(MotionError::UnsupportedMovement {
                body: self.body.body,
                motor_base: self.body.motor_base,
                movement,
            })?;
        if std::ptr::eq(package, self.controller.package()) {
            self.movement = movement;
            return Ok(());
        }
        let switch_blend = SwitchBlend::from_sensors(sensors)?;
        let needs_weights = self.weight_cache_required || self.controller.has_prepared_weights();
        self.controller = Controller::for_package(package);
        self.movement = movement;
        self.switch_blend = Some(switch_blend);
        self.weight_cache_required = needs_weights;
        Ok(())
    }

    /// Start a new episode of the active package from the measured joint pose.
    ///
    /// This clears action feedback and filter history while keeping the active
    /// package and any prepared weight cache. A failed tick can leave those
    /// state values advanced, so stop and hold the robot, then call this before
    /// rearming. A nonfinite measured pose leaves the controller unchanged.
    pub fn reset(&mut self, sensors: &Sensors) -> Result<(), MotionError> {
        let switch_blend = SwitchBlend::from_sensors(sensors)?;
        self.controller.reset();
        self.switch_blend = Some(switch_blend);
        Ok(())
    }

    /// Step the active package and blend its target from the pose measured at
    /// the last selection. A failed step leaves the controller and blend state
    /// unchanged.
    pub fn step(
        &mut self,
        sensors: &Sensors,
        command: &Command,
    ) -> Result<JointTargets, ControlError> {
        if self.weight_cache_required && !self.controller.has_prepared_weights() {
            return Err(ControlError::WeightCacheRequired);
        }
        self.weight_cache_required = false;
        let mut targets = self.controller.step(sensors, command)?;
        if let Some(blend) = &mut self.switch_blend {
            let fraction = 1.0 - f32::from(blend.steps_left) / f32::from(SWITCH_BLEND_STEPS);
            for (target, from) in targets.position_rad.iter_mut().zip(blend.from) {
                *target = (from + (*target - from) * fraction)
                    .clamp(-std::f32::consts::PI, std::f32::consts::PI);
            }
            blend.steps_left -= 1;
            if blend.steps_left == 0 {
                self.switch_blend = None;
            }
        }
        Ok(targets)
    }
}
