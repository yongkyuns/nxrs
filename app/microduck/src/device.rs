//! The synchronous robot boundary: one body observation and one set of targets.
//!
//! A device owns acquisition and actuator I/O. Desired motion remains a separate
//! application command, whether it arrives from a simulator or a radio client.

use crate::{Command, ControlError, Controller, JointTargets, MovementController, Sensors};
use std::time::Instant;

/// A complete robot, rather than a worker or queue for every joint or sensor.
/// Implementations return calibrated trunk/joint measurements in SI units.
/// For a physical device, both calls receive the same exclusive deadline. Bound
/// waits to that deadline and return an error for stale data. Before admitting
/// a write, account for the full transfer, including any queued bytes. Return
/// success only after sending the complete targets. A reply-driven device may
/// omit the deadline.
pub trait RobotIo {
    type Error;

    fn read_sensors(&mut self, deadline: Option<Instant>) -> Result<Sensors, Self::Error>;
    fn write_targets(
        &mut self,
        targets: &JointTargets,
        deadline: Option<Instant>,
    ) -> Result<(), Self::Error>;
}

/// A controller that can produce one step inside [`control_tick`].
pub trait PolicyStep {
    fn step(&mut self, sensors: &Sensors, command: &Command) -> Result<JointTargets, ControlError>;
}

impl PolicyStep for Controller {
    fn step(&mut self, sensors: &Sensors, command: &Command) -> Result<JointTargets, ControlError> {
        Controller::step(self, sensors, command)
    }
}

impl PolicyStep for MovementController {
    fn step(&mut self, sensors: &Sensors, command: &Command) -> Result<JointTargets, ControlError> {
        MovementController::step(self, sensors, command)
    }
}

#[derive(Debug, PartialEq)]
pub enum TickError<E> {
    DeadlineExceeded,
    Read(E),
    Control(ControlError),
    Write(E),
}

/// Run one read → policy → write step. Physical callers pass the control
/// release's absolute deadline. A reply-driven caller passes `None`.
///
/// If the deadline expires before writing, no new targets reach the device.
/// On any failure the physical caller must stop the episode and handle the
/// actuators. Reset a [`Controller`] with [`Controller::reset`], or a
/// [`MovementController`] with [`MovementController::reset`], before rearming;
/// a failed or skipped write may follow a successful inference.
pub fn control_tick<D: RobotIo, C: PolicyStep>(
    controller: &mut C,
    device: &mut D,
    command: &Command,
    deadline: Option<Instant>,
) -> Result<JointTargets, TickError<D::Error>> {
    control_tick_with_clock(controller, device, command, deadline, Instant::now)
}

fn control_tick_with_clock<D: RobotIo, C: PolicyStep>(
    controller: &mut C,
    device: &mut D,
    command: &Command,
    deadline: Option<Instant>,
    mut now: impl FnMut() -> Instant,
) -> Result<JointTargets, TickError<D::Error>> {
    let mut check_deadline = || {
        if deadline.is_some_and(|limit| now() >= limit) {
            return Err(TickError::DeadlineExceeded);
        }
        Ok(())
    };
    check_deadline()?;
    let sensors = device.read_sensors(deadline).map_err(TickError::Read)?;
    check_deadline()?;
    let targets = controller
        .step(&sensors, command)
        .map_err(TickError::Control)?;
    check_deadline()?;
    device
        .write_targets(&targets, deadline)
        .map_err(TickError::Write)?;
    Ok(targets)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::convert::Infallible;
    use std::time::Duration;

    #[derive(Default)]
    struct Device {
        read: Option<Instant>,
        write: Option<Instant>,
    }

    impl RobotIo for Device {
        type Error = Infallible;

        fn read_sensors(&mut self, deadline: Option<Instant>) -> Result<Sensors, Self::Error> {
            self.read = deadline;
            Ok(Sensors::default())
        }

        fn write_targets(
            &mut self,
            _: &JointTargets,
            deadline: Option<Instant>,
        ) -> Result<(), Self::Error> {
            self.write = deadline;
            Ok(())
        }
    }

    #[test]
    fn one_deadline_applies_to_acquisition_inference_and_actuation() {
        let before = Instant::now();
        let deadline = before + Duration::from_millis(20);
        // Expire at admission, after acquisition, after inference, or never.
        for expires_at in 0..=3 {
            let mut device = Device::default();
            let mut clock = (0..).map(|check| {
                if check >= expires_at {
                    deadline
                } else {
                    before
                }
            });
            let result = control_tick_with_clock(
                &mut Controller::new(),
                &mut device,
                &Command::default(),
                Some(deadline),
                || clock.next().unwrap(),
            );
            assert_eq!(device.read, (expires_at > 0).then_some(deadline));
            assert_eq!(device.write, (expires_at == 3).then_some(deadline));
            if expires_at < 3 {
                assert_eq!(result, Err(TickError::DeadlineExceeded));
            } else {
                assert!(result.is_ok());
            }
        }
    }
}
