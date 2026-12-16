//! A RobotIo adapter for exercising the reference robot's bus in QEMU.
use super::tty::{Serial, IMU_ID};
use half::f16;
use microduck::{
    control_tick, Command, Controller, JointState, JointTargets, RobotIo, Sensors, TickError,
    CONTROL_HZ, JOINT_COUNT,
};
use nxrs_dynamixel::{
    write_xl330_positions, Error, FeedbackRead, JointFeedback, FEEDBACK_ADDRESS, FEEDBACK_BYTES,
};
use std::{
    f32::consts::{PI, TAU},
    io,
    time::{Duration, Instant},
};

const JOINT_IDS: [u8; JOINT_COUNT] = [20, 21, 22, 23, 24, 30, 31, 32, 33, 34, 10, 11, 12, 13, 14];
const DEVICE_IDS: [u8; JOINT_COUNT + 1] = {
    let mut ids = [IMU_ID; JOINT_COUNT + 1];
    ids.split_at_mut(1).1.copy_from_slice(&JOINT_IDS);
    ids
};
const PEER_REGISTER: u16 = 0x7fff;
const BUDGET: Duration = Duration::from_millis(500);
const ANGLE_PER_COUNT: f32 = TAU / 4096.0;
const SPEED_PER_COUNT: f32 = 0.229 * TAU / 60.0;
const GYRO_PER_COUNT: f32 = 0.0175 * PI / 180.0;
const GAIN: u16 = 200;

struct Robot {
    serial: Serial,
    feedback: FeedbackRead<'static>,
    next_sample: Option<Sensors>,
}

impl Robot {
    fn sample(&mut self) -> Result<Sensors, Error> {
        let mut blocks = [[0; FEEDBACK_BYTES]; DEVICE_IDS.len()];
        self.feedback.read(&mut self.serial, &mut blocks)?;
        let [imu, joints @ ..] = blocks;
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
        let feedback = joints.map(|block| JointFeedback::from_xl330(&block));
        let sample = Sensors {
            gyro_rad_s: [gz, gy, -gx],
            gravity: [
                2.0 * (x * x + y * y) / unit - 1.0,
                -2.0 * (w * x + y * z) / unit,
                -2.0 * (w * y - x * z) / unit,
            ],
            joints: JointState {
                position_rad: feedback.map(|joint| joint.position as f32 * ANGLE_PER_COUNT - PI),
                velocity_rad_s: feedback.map(|joint| joint.velocity as f32 * SPEED_PER_COUNT),
            },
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
            return Err(Error::InvalidTargets);
        }
        let counts = targets
            .position_rad
            .map(|angle| ((angle + PI) / ANGLE_PER_COUNT).round().clamp(0.0, 4095.0) as u16);
        write_xl330_positions(&mut self.serial, &JOINT_IDS, &counts)?;
        // The ordered peer applies the goal before answering the next read.
        // This confirmation is also the next reply-driven observation.
        self.next_sample = Some(self.sample()?);
        Ok(())
    }
}

// The private register admits only the QEMU peer to this write fixture.
fn check_peer(serial: &mut Serial) -> Result<(), Error> {
    let mut identity = [[0; 4]];
    FeedbackRead::new(PEER_REGISTER, &[IMU_ID])?.read(serial, &mut identity)?;
    if Instant::now() >= serial.deadline {
        return Err(Error::Io(io::ErrorKind::TimedOut.into()));
    }
    if &identity[0] != b"NXRS" {
        return Err(Error::UnexpectedReply);
    }
    Ok(())
}

pub(super) fn run(mut args: impl Iterator<Item = String>) -> Result<(), TickError<Error>> {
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
    let mut robot = Robot {
        serial: Serial::open().map_err(|error| TickError::Read(Error::Io(error)))?,
        feedback: FeedbackRead::new(FEEDBACK_ADDRESS, &DEVICE_IDS).map_err(TickError::Read)?,
        next_sample: None,
    };
    robot.serial.deadline = Instant::now() + BUDGET;
    check_peer(&mut robot.serial).map_err(TickError::Read)?;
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
    println!("MICRODUCK_DXL_PIL steps={steps}");
    Ok(())
}
