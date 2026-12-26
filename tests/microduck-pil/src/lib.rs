//! Processor-in-the-loop mock robot over a caller-owned byte stream.
//!
//! The host advances physics by one 20 ms interval after each successful step.
//! No wall-clock pacing is implied. The same code runs on CoreS3 and the host.

#![forbid(unsafe_code)]

pub mod wire;

use microduck::{
    control_tick, Command, Controller, JointState, JointTargets, RobotIo, Sensors, ACTION_LEN,
};
use std::convert::Infallible;
use std::io::{self, Read, Write};
use std::time::{Duration, Instant};
use wire::{Decoder, Frame, MAX_PAYLOAD, RESET, STEP, STOP};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u32)]
pub enum Status {
    Ok = 0,
    NoSession = 1,
    WrongSession = 2,
    BadSequence = 3,
    InvalidInput = 4,
    ConflictingDuplicate = 5,
    BadRequest = 6,
}

/// One atomic observation supplied by MuJoCo. Application intent is deliberately
/// outside RobotIo, even though this test link carries both in the same packet.
struct MockRobot {
    sensors: Sensors,
    targets: Option<JointTargets>,
}

impl RobotIo for MockRobot {
    type Error = Infallible;

    fn read_sensors(&mut self, _: Option<Instant>) -> Result<Sensors, Self::Error> {
        Ok(self.sensors)
    }

    fn write_targets(
        &mut self,
        targets: &JointTargets,
        _: Option<Instant>,
    ) -> Result<(), Self::Error> {
        self.targets = Some(*targets);
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, Default)]
pub struct Measurements {
    pub steps: u32,
    pub duplicates: u32,
    pub rejected: u32,
    pub control_total: Duration,
    pub control_min: Option<Duration>,
    pub control_max: Duration,
    pub control_overruns: u32,
    pub discarded_bytes: u64,
}

/// Fixed controller storage and a single cached transaction. It never evaluates
/// an accepted step twice, including when a response is lost and retransmitted.
#[derive(Default)]
pub struct Session {
    controller: Controller,
    session: Option<u32>,
    next_step: u32,
    cached: Option<(Frame, Frame)>,
    measurements: Measurements,
}

impl Session {
    /// Prepare the optional split-heap model before acquiring a binary console.
    pub fn prepare_weights(&mut self) -> Result<usize, os::execution::memory::Error> {
        self.controller.prepare_weights()
    }

    pub fn prepare_weight_cache(
        &mut self,
        cache: microduck::WeightCache,
    ) -> Result<usize, os::execution::memory::Error> {
        self.controller.prepare_weight_cache(cache)
    }

    pub fn measurements(&self) -> Measurements {
        self.measurements
    }

    /// Return a reply and whether an acknowledged STOP ended this connection.
    /// Callers must deliver the reply before releasing the stream.
    pub fn process(&mut self, request: &Frame) -> (Frame, bool) {
        self.process_with_command(request, &mut || None)
    }

    fn process_with_command(
        &mut self,
        request: &Frame,
        velocity: &mut impl FnMut() -> Option<[f32; 3]>,
    ) -> (Frame, bool) {
        if request.session() == 0 {
            return self.reject(request, Status::BadRequest);
        }
        if request.kind() == RESET {
            if request.step() != 0 || !request.payload().is_empty() {
                return self.reject(request, Status::BadRequest);
            }
            if self.session == Some(request.session()) {
                if self.next_step != 0 {
                    return self.reject(request, Status::BadSequence);
                }
                // A retransmitted reset cannot reset an episode already begun.
                return (reply(request, Status::Ok, 0, None, None), false);
            }
            self.controller.reset();
            self.session = Some(request.session());
            self.next_step = 0;
            self.cached = None;
            return (reply(request, Status::Ok, 0, None, None), false);
        }
        match self.session {
            None => return self.reject(request, Status::NoSession),
            Some(id) if id != request.session() => {
                return self.reject(request, Status::WrongSession)
            }
            _ => {}
        }
        if request.kind() == STEP {
            if let Some((prior, response)) = &self.cached {
                if request.step() == prior.step() {
                    if request == prior {
                        self.measurements.duplicates =
                            self.measurements.duplicates.saturating_add(1);
                        return (*response, false);
                    }
                    return self.reject(request, Status::ConflictingDuplicate);
                }
            }
        }
        if request.step() != self.next_step {
            return self.reject(request, Status::BadSequence);
        }
        if request.kind() == STOP && request.payload().is_empty() {
            self.session = None;
            self.cached = None;
            return (reply(request, Status::Ok, 0, None, None), true);
        }
        if request.kind() != STEP || request.payload().len() != MAX_PAYLOAD {
            return self.reject(request, Status::BadRequest);
        }
        // Leave one sequence value for STOP; wrapping would alias old traffic.
        if self.next_step == u32::MAX {
            return self.reject(request, Status::BadSequence);
        }
        let Some((sensors, mut command)) = decode_input(request.payload()) else {
            return self.reject(request, Status::InvalidInput);
        };
        let started = Instant::now();
        if let Some(selected) = velocity() {
            command = Command {
                velocity: selected,
                ..Command::default()
            };
        }
        let mut device = MockRobot {
            sensors,
            targets: None,
        };
        let result = control_tick(&mut self.controller, &mut device, &command, None);
        let Some(targets) = result.ok().and(device.targets) else {
            return self.reject(request, Status::InvalidInput);
        };
        let elapsed = started.elapsed();
        self.measurements.steps = self.measurements.steps.saturating_add(1);
        self.measurements.control_total = self.measurements.control_total.saturating_add(elapsed);
        self.measurements.control_min = Some(
            self.measurements
                .control_min
                .map_or(elapsed, |v| v.min(elapsed)),
        );
        self.measurements.control_max = self.measurements.control_max.max(elapsed);
        self.measurements.control_overruns = self
            .measurements
            .control_overruns
            .saturating_add(u32::from(elapsed > Duration::from_millis(20)));
        let micros = elapsed.as_micros().min(u128::from(u32::MAX)) as u32;
        let response = reply(
            request,
            Status::Ok,
            micros,
            Some(&targets),
            Some(self.controller.raw_action()),
        );
        self.cached = Some((*request, response));
        self.next_step += 1;
        (response, false)
    }

    fn reject(&mut self, request: &Frame, status: Status) -> (Frame, bool) {
        self.measurements.rejected = self.measurements.rejected.saturating_add(1);
        (reply(request, status, 0, None, None), false)
    }
}

fn reply(
    request: &Frame,
    status: Status,
    micros: u32,
    targets: Option<&JointTargets>,
    raw_action: Option<&[f32; ACTION_LEN]>,
) -> Frame {
    let mut payload = [0; 128];
    payload[..4].copy_from_slice(&(status as u32).to_le_bytes());
    payload[4..8].copy_from_slice(&micros.to_le_bytes());
    if let Some(targets) = targets {
        payload[8..10].copy_from_slice(&targets.gain.to_le_bytes());
        payload[10..12].copy_from_slice(&targets.clamped_joints.to_le_bytes());
        for (bytes, value) in payload[12..72]
            .as_chunks_mut::<4>()
            .0
            .iter_mut()
            .zip(targets.position_rad)
        {
            bytes.copy_from_slice(&value.to_le_bytes());
        }
    }
    if let Some(action) = raw_action {
        for (bytes, value) in payload[72..].as_chunks_mut::<4>().0.iter_mut().zip(action) {
            bytes.copy_from_slice(&value.to_le_bytes());
        }
    }
    Frame::new(
        request.kind() | 0x80,
        request.session(),
        request.step(),
        &payload,
    )
    .unwrap()
}

fn decode_input(payload: &[u8]) -> Option<(Sensors, Command)> {
    let mut values = [0_f32; 47];
    for (value, bytes) in values.iter_mut().zip(payload.as_chunks::<4>().0) {
        *value = f32::from_le_bytes(*bytes);
        if !value.is_finite() {
            return None;
        }
    }
    Some((
        Sensors {
            gyro_rad_s: values[..3].try_into().ok()?,
            gravity: values[3..6].try_into().ok()?,
            joints: JointState {
                position_rad: values[6..21].try_into().ok()?,
                velocity_rad_s: values[21..36].try_into().ok()?,
            },
        },
        Command {
            velocity: values[36..39].try_into().ok()?,
            head: values[39..43].try_into().ok()?,
            body: values[43..46].try_into().ok()?,
            mouth_open: values[46],
        },
    ))
}

/// Encode the typed contract for a peer or a transport qualification fixture.
pub fn step_request(session: u32, step: u32, sensors: &Sensors, command: &Command) -> Frame {
    let mut payload = [0; MAX_PAYLOAD];
    let values = sensors
        .gyro_rad_s
        .iter()
        .chain(&sensors.gravity)
        .chain(&sensors.joints.position_rad)
        .chain(&sensors.joints.velocity_rad_s)
        .chain(&command.velocity)
        .chain(&command.head)
        .chain(&command.body)
        .chain(std::iter::once(&command.mouth_open));
    for (bytes, value) in payload.as_chunks_mut::<4>().0.iter_mut().zip(values) {
        bytes.copy_from_slice(&value.to_le_bytes());
    }
    Frame::new(STEP, session, step, &payload).unwrap()
}

/// Serve one stop-and-wait connection, without logs or allocation in the loop.
/// The transport must bound each Read/Write. A frame also has a one-second wall
/// budget checked between reads, so junk cannot keep it alive indefinitely.
/// Blocking host stdin is a test transport; the host owns its process timeout.
pub fn serve(stream: &mut (impl Read + Write), session: &mut Session) -> io::Result<()> {
    serve_with_commands(stream, session, || None)
}

pub fn serve_with_commands(
    stream: &mut (impl Read + Write),
    session: &mut Session,
    mut velocity: impl FnMut() -> Option<[f32; 3]>,
) -> io::Result<()> {
    let mut decoder = Decoder::default();
    let mut bytes = [0; 256];
    let mut frame_started = Instant::now();
    loop {
        if frame_started.elapsed() > Duration::from_secs(1) {
            return Err(io::ErrorKind::TimedOut.into());
        }
        let count = match stream.read(&mut bytes) {
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            other => other?,
        };
        if count == 0 {
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
        for &byte in &bytes[..count] {
            let mut received = decoder.push(byte);
            while let Some(frame) = received {
                let (response, stop) = session.process_with_command(&frame, &mut velocity);
                write_frame(stream, response.as_bytes())?;
                stream.flush()?;
                session.measurements.discarded_bytes = decoder.discarded_bytes();
                if stop {
                    return Ok(());
                }
                frame_started = Instant::now();
                received = decoder.take_frame();
            }
        }
    }
}

fn write_frame(stream: &mut impl Write, mut bytes: &[u8]) -> io::Result<()> {
    let started = Instant::now();
    while !bytes.is_empty() {
        if started.elapsed() > Duration::from_secs(1) {
            return Err(io::ErrorKind::TimedOut.into());
        }
        match stream.write(bytes) {
            Ok(0) => return Err(io::ErrorKind::WriteZero.into()),
            Ok(count) => bytes = &bytes[count..],
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
            Err(error) => return Err(error),
        }
    }
    Ok(())
}
