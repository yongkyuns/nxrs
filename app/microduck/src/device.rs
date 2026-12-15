//! The synchronous robot boundary: one body observation and one set of targets.
//!
//! A device owns acquisition and actuator I/O. Desired motion remains a separate
//! application command, whether it arrives from a simulator or a radio client.

use crate::{Command, ControlError, Controller, JointTargets, Sensors};

/// A complete robot, rather than a worker or queue for every joint or sensor.
/// Implementations return calibrated trunk/joint measurements in SI units.
/// A physical implementation must bound its I/O and report stale acquisition.
pub trait RobotIo {
    type Error;

    fn read_sensors(&mut self) -> Result<Sensors, Self::Error>;
    fn write_targets(&mut self, targets: &JointTargets) -> Result<(), Self::Error>;
}

#[derive(Debug, PartialEq)]
pub enum TickError<E> {
    Read(E),
    Control(ControlError),
    Write(E),
}

/// The same read → policy → write path serves simulated and physical devices.
/// A read/control failure writes nothing. A write failure leaves the numerical
/// controller advanced; its owner must stop the episode, not silently retry it.
pub fn control_tick<D: RobotIo>(
    controller: &mut Controller,
    device: &mut D,
    command: &Command,
) -> Result<JointTargets, TickError<D::Error>> {
    let sensors = device.read_sensors().map_err(TickError::Read)?;
    let targets = controller
        .step(&sensors, command)
        .map_err(TickError::Control)?;
    device.write_targets(&targets).map_err(TickError::Write)?;
    Ok(targets)
}
