//! A RobotIo adapter for exercising servo buses in QEMU.
use super::tty::{Serial, IMU_ID};
use half::f16;
use microduck::{
    control_tick, Command, Controller, JointState, JointTargets, RobotIo, Sensors, TickError,
    CONTROL_HZ, JOINT_COUNT,
};
use nxrs_dynamixel::{
    write_xl330_positions, FeedbackRead, JointFeedback, FEEDBACK_ADDRESS, FEEDBACK_BYTES,
};
use std::{
    f32::consts::{PI, TAU},
    fmt, io,
    time::{Duration, Instant},
};

const JOINT_IDS: [u8; JOINT_COUNT] = [20, 21, 22, 23, 24, 30, 31, 32, 33, 34, 10, 11, 12, 13, 14];
const DEVICE_IDS: [u8; JOINT_COUNT + 1] = {
    let mut ids = [IMU_ID; JOINT_COUNT + 1];
    ids.split_at_mut(1).1.copy_from_slice(&JOINT_IDS);
    ids
};
const DYNAMIXEL_PEER_REGISTER: u16 = 0x7fff;
const FEETECH_PEER_REGISTER: u8 = 0xf0;
const BUDGET: Duration = Duration::from_millis(500);
const ANGLE_PER_COUNT: f32 = TAU / 4096.0;
const HD1910_SPEED_PER_COUNT: f32 = 0.732 * TAU / 60.0;
const HD1910_GOAL_TORQUE: u16 = 980;
const SPEED_PER_COUNT: f32 = 0.229 * TAU / 60.0;
const GYRO_PER_COUNT: f32 = 0.0175 * PI / 180.0;
const GAIN: u16 = 200;

struct Robot {
    serial: Serial,
    bus: Bus,
    next_sample: Option<Sensors>,
}

impl Robot {
    fn sample(&mut self) -> Result<Sensors, Error> {
        let mut blocks = [[0; FEEDBACK_BYTES]; DEVICE_IDS.len()];
        let joints = self.bus.read(&mut self.serial, &mut blocks)?;
        let imu = blocks[0];
        let [x, y, z] = [6, 8, 10].map(|i| f16::from_le_bytes([imu[i], imu[i + 1]]).to_f32());
        let norm = x * x + y * y + z * z;
        if !(0.0 < norm && norm <= 1.02) {
            return Err(Error::Io(io::ErrorKind::InvalidData.into()));
        }
        let w = (1.0 - norm).max(0.0).sqrt();
        let unit = norm + w * w;
        // The reference trunk mount maps sensor axes to [z, y, -x].
        let [gx, gy, gz] =
            [0, 2, 4].map(|i| i16::from_le_bytes([imu[i], imu[i + 1]]) as f32 * GYRO_PER_COUNT);
        let sample = Sensors {
            gyro_rad_s: [gz, gy, -gx],
            gravity: [
                2.0 * (x * x + y * y) / unit - 1.0,
                -2.0 * (w * x + y * z) / unit,
                -2.0 * (w * y - x * z) / unit,
            ],
            joints,
        };
        if Instant::now() >= self.serial.deadline {
            return Err(Error::Io(io::ErrorKind::TimedOut.into()));
        }
        Ok(sample)
    }
}

impl RobotIo for Robot {
    type Error = Error;

    fn read_sensors(&mut self, deadline: Option<Instant>) -> Result<Sensors, Error> {
        self.serial.deadline = deadline.unwrap_or(self.serial.deadline);
        match self.next_sample.take() {
            Some(sample) => Ok(sample),
            None => self.sample(),
        }
    }

    fn write_targets(
        &mut self,
        targets: &JointTargets,
        deadline: Option<Instant>,
    ) -> Result<(), Error> {
        self.serial.deadline = deadline.unwrap_or(self.serial.deadline);
        if targets.gain != GAIN {
            return Err(Error::Io(io::ErrorKind::InvalidInput.into()));
        }
        let counts = targets
            .position_rad
            .map(|angle| ((angle + PI) / ANGLE_PER_COUNT).round().clamp(0.0, 4095.0) as u16);
        self.bus.write(&mut self.serial, &counts)?;
        // The ordered peer applies the goal before answering the next read.
        // This confirmation is also the next reply-driven observation.
        self.next_sample = Some(self.sample()?);
        Ok(())
    }
}

pub(super) enum Error {
    Io(io::Error),
    Dynamixel(nxrs_dynamixel::Error),
    Feetech(nxrs_feetech::Error),
}

impl fmt::Debug for Error {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(error) => fmt::Debug::fmt(error, formatter),
            Self::Dynamixel(error) => fmt::Debug::fmt(error, formatter),
            Self::Feetech(error) => fmt::Debug::fmt(error, formatter),
        }
    }
}

enum Bus {
    Dynamixel(FeedbackRead<'static>),
    Feetech {
        feedback: nxrs_feetech::Group<'static>,
        goals: nxrs_feetech::Group<'static>,
    },
}

impl Bus {
    // The private registers admit only the QEMU peer to either write fixture.
    fn check_peer(&self, serial: &mut Serial) -> Result<(), Error> {
        let mut identity = [[0; 4]];
        match self {
            Self::Dynamixel(_) => FeedbackRead::new(DYNAMIXEL_PEER_REGISTER, &[IMU_ID])
                .and_then(|request| request.read(serial, &mut identity))
                .map_err(Error::Dynamixel)?,
            Self::Feetech { .. } => nxrs_feetech::Group::new(&[IMU_ID])
                .and_then(|group| group.read(serial, FEETECH_PEER_REGISTER, &mut identity))
                .map_err(Error::Feetech)?,
        }
        if Instant::now() >= serial.deadline {
            return Err(Error::Io(io::ErrorKind::TimedOut.into()));
        }
        if &identity[0] != b"NXRS" {
            return Err(Error::Io(io::ErrorKind::InvalidData.into()));
        }
        Ok(())
    }

    fn read(
        &self,
        serial: &mut Serial,
        blocks: &mut [[u8; FEEDBACK_BYTES]; DEVICE_IDS.len()],
    ) -> Result<JointState, Error> {
        let mut state = JointState {
            position_rad: [0.0; JOINT_COUNT],
            velocity_rad_s: [0.0; JOINT_COUNT],
        };
        match self {
            Self::Dynamixel(feedback) => {
                feedback.read(serial, blocks).map_err(Error::Dynamixel)?;
                for (i, block) in blocks[1..].iter().enumerate() {
                    let joint = JointFeedback::from_xl330(block);
                    state.position_rad[i] = joint.position as f32 * ANGLE_PER_COUNT - PI;
                    state.velocity_rad_s[i] = joint.velocity as f32 * SPEED_PER_COUNT;
                }
            }
            Self::Feetech { feedback, .. } => {
                feedback
                    .read(serial, nxrs_feetech::PRESENT_POSITION, blocks)
                    .map_err(Error::Feetech)?;
                for (i, block) in blocks[1..].iter().enumerate() {
                    let joint = nxrs_feetech::JointFeedback::from_registers([
                        block[0], block[1], block[2], block[3],
                    ])
                    .map_err(Error::Feetech)?;
                    state.position_rad[i] = joint.position as f32 * ANGLE_PER_COUNT - PI;
                    state.velocity_rad_s[i] = joint.speed as f32 * HD1910_SPEED_PER_COUNT;
                }
            }
        }
        Ok(state)
    }

    fn write(&self, serial: &mut Serial, counts: &[u16; JOINT_COUNT]) -> Result<(), Error> {
        match self {
            Self::Dynamixel(_) => {
                write_xl330_positions(serial, &JOINT_IDS, counts).map_err(Error::Dynamixel)
            }
            Self::Feetech { goals, .. } => goals
                .write_hd1910_positions(serial, counts, HD1910_GOAL_TORQUE)
                .map_err(Error::Feetech),
        }
    }
}

pub(super) fn run(
    mut args: impl Iterator<Item = String>,
    feetech: bool,
) -> Result<(), TickError<Error>> {
    let Some(steps) = args.next().and_then(|arg| arg.parse::<u32>().ok()) else {
        return Err(TickError::Read(Error::Io(
            io::ErrorKind::InvalidInput.into(),
        )));
    };
    if steps == 0 || args.next().is_some() {
        return Err(TickError::Read(Error::Io(
            io::ErrorKind::InvalidInput.into(),
        )));
    }
    let bus = if feetech {
        let group = |ids| {
            nxrs_feetech::Group::new(ids).map_err(|error| TickError::Read(Error::Feetech(error)))
        };
        Bus::Feetech {
            feedback: group(&DEVICE_IDS)?,
            goals: group(&JOINT_IDS)?,
        }
    } else {
        let request = FeedbackRead::new(FEEDBACK_ADDRESS, &DEVICE_IDS)
            .map_err(|error| TickError::Read(Error::Dynamixel(error)))?;
        Bus::Dynamixel(request)
    };
    let mut robot = Robot {
        serial: Serial::open().map_err(|error| TickError::Read(Error::Io(error)))?,
        bus,
        next_sample: None,
    };
    robot.serial.deadline = Instant::now() + BUDGET;
    robot
        .bus
        .check_peer(&mut robot.serial)
        .map_err(TickError::Read)?;
    let mut controller = Controller::new();
    let mut command = Command::default();
    for step in 0..steps {
        if step == 2 * CONTROL_HZ {
            command.velocity[0] = 0.25;
        }
        control_tick(
            &mut controller,
            &mut robot,
            &command,
            Some(Instant::now() + BUDGET),
        )?;
    }
    robot.serial.finish();
    let protocol = if feetech { "FEETECH" } else { "DXL" };
    println!("MICRODUCK_{protocol}_PIL steps={steps}");
    Ok(())
}
