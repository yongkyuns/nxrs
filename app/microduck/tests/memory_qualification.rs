//! Isolated process: libtest's concurrent harness allocations cannot enter a window.
#![forbid(unsafe_code)]

use microduck::pil::{
    self,
    wire::{Decoder, Frame, MAX_FRAME, MAX_PAYLOAD, RESET, STEP, STOP},
    Session,
};
use microduck::{Command, ControlError, Controller, Sensors};
use nxrs_allocation_probe::Tracking;
use std::alloc::System;
use std::hint::black_box;
use std::io::{self, Read, Write};

#[global_allocator]
static ALLOCATOR: Tracking<System> = Tracking::new(System);

fn main() {
    nxrs_allocation_probe::begin_measurement();
    let before = ALLOCATOR.snapshot();
    {
        // Includes construction, cold first use, steady state, errors, reset,
        // and destruction; not just a warmed inference kernel.
        let mut controller = Controller::new();
        let sensors = Sensors::default();
        let command = Command::default();
        for _ in 0..16 {
            black_box(
                controller
                    .step(black_box(&sensors), black_box(&command))
                    .unwrap(),
            );
        }
        let mut invalid = sensors;
        invalid.gravity[0] = f32::NAN;
        assert_eq!(
            controller.step(&invalid, &command),
            Err(ControlError::NonFiniteInput)
        );
        let overflow = Command {
            head: [f32::MAX; 4],
            ..command
        };
        assert_eq!(
            controller.step(&sensors, &overflow),
            Err(ControlError::NonFiniteAction)
        );
        controller.reset();
        black_box(controller.step(&sensors, &command).unwrap());
    }
    let after = ALLOCATOR.snapshot();
    after.no_allocator_calls_since(before).unwrap();
    after.report(before, "microduck", "controller", "whole-lifetime");

    let before = ALLOCATOR.snapshot();
    qualify_pil();
    let after = ALLOCATOR.snapshot();
    after.no_allocator_calls_since(before).unwrap();
    after.report(before, "microduck", "pil", "whole-lifetime");
}

/// Fixed storage makes the transport part of the measured window as well. The
/// fragment sizes force reads and writes to finish over multiple calls.
struct TestStream {
    input: [u8; 8 * MAX_FRAME],
    input_len: usize,
    input_read: usize,
    output: [u8; 8 * MAX_FRAME],
    output_len: usize,
    fail_writes: bool,
}

impl TestStream {
    fn new() -> Self {
        Self {
            input: [0; 8 * MAX_FRAME],
            input_len: 0,
            input_read: 0,
            output: [0; 8 * MAX_FRAME],
            output_len: 0,
            fail_writes: false,
        }
    }

    fn append(&mut self, bytes: &[u8]) {
        let end = self.input_len + bytes.len();
        self.input[self.input_len..end].copy_from_slice(bytes);
        self.input_len = end;
    }
}

impl Read for TestStream {
    fn read(&mut self, output: &mut [u8]) -> io::Result<usize> {
        let count = output.len().min(11).min(self.input_len - self.input_read);
        output[..count].copy_from_slice(&self.input[self.input_read..self.input_read + count]);
        self.input_read += count;
        Ok(count)
    }
}

impl Write for TestStream {
    fn write(&mut self, input: &[u8]) -> io::Result<usize> {
        if self.fail_writes {
            return Err(io::ErrorKind::BrokenPipe.into());
        }
        let count = input.len().min(7).min(self.output.len() - self.output_len);
        self.output[self.output_len..self.output_len + count].copy_from_slice(&input[..count]);
        self.output_len += count;
        Ok(count)
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

fn input_payload() -> [u8; MAX_PAYLOAD] {
    let sensors = Sensors::default();
    let command = Command::default();
    let values = sensors
        .gyro_rad_s
        .into_iter()
        .chain(sensors.gravity)
        .chain(sensors.joints.position_rad)
        .chain(sensors.joints.velocity_rad_s)
        .chain(command.velocity)
        .chain(command.head)
        .chain(command.body)
        .chain([command.mouth_open]);
    let mut payload = [0; MAX_PAYLOAD];
    for (bytes, value) in payload.as_chunks_mut::<4>().0.iter_mut().zip(values) {
        bytes.copy_from_slice(&value.to_le_bytes());
    }
    payload
}

fn qualify_pil() {
    let mut stream = TestStream::new();
    let mut session = Session::default();
    let payload = input_payload();
    let reset = Frame::new(RESET, 7, 0, &[]).unwrap();
    let first = Frame::new(STEP, 7, 0, &payload).unwrap();
    // Cold failure, before a simulator establishes its session.
    black_box(session.process(&first));

    stream.append(b"boot\r\n");
    let mut damaged = [0; MAX_FRAME];
    let size = reset.as_bytes().len();
    damaged[..size].copy_from_slice(reset.as_bytes());
    damaged[size - 1] ^= 1;
    stream.append(&damaged[..size]);
    stream.append(reset.as_bytes());
    stream.append(first.as_bytes());
    stream.append(first.as_bytes());

    let mut conflicting = payload;
    conflicting[36 * 4..37 * 4].copy_from_slice(&0.1_f32.to_le_bytes());
    stream.append(Frame::new(STEP, 7, 0, &conflicting).unwrap().as_bytes());
    let mut invalid = payload;
    invalid[3 * 4..4 * 4].copy_from_slice(&f32::NAN.to_le_bytes());
    stream.append(Frame::new(STEP, 7, 1, &invalid).unwrap().as_bytes());
    stream.append(Frame::new(STEP, 7, 1, &payload).unwrap().as_bytes());
    stream.append(Frame::new(STOP, 7, 2, &[]).unwrap().as_bytes());
    pil::serve(&mut stream, &mut session).unwrap();

    let measured = session.measurements();
    assert_eq!(measured.steps, 2);
    assert_eq!(measured.duplicates, 1);
    assert_eq!(measured.rejected, 3);
    assert_eq!(measured.discarded_bytes, 6 + size as u64);

    let mut decoder = Decoder::default();
    let expected_statuses = [0, 0, 0, 5, 4, 0, 0];
    let mut responses = 0;
    let mut accepted = None;
    for &byte in &stream.output[..stream.output_len] {
        if let Some(response) = decoder.push(byte) {
            let status = u32::from_le_bytes(response.payload()[..4].try_into().unwrap());
            assert_eq!(status, expected_statuses[responses]);
            if responses == 1 {
                accepted = Some(response);
            }
            if responses == 2 {
                assert_eq!(Some(response), accepted);
            }
            responses += 1;
        }
    }
    assert_eq!(responses, expected_statuses.len());

    // A new episode clears raw action and target history while preserving the
    // stream's allocation-free lifecycle and its accumulated measurements.
    session.process(&Frame::new(RESET, 8, 0, &[]).unwrap());
    let (restarted, _) = session.process(&Frame::new(STEP, 8, 0, &payload).unwrap());
    assert_eq!(
        &restarted.payload()[12..72],
        &accepted.unwrap().payload()[12..72]
    );

    assert_eq!(
        pil::serve(&mut TestStream::new(), &mut Session::default())
            .unwrap_err()
            .kind(),
        io::ErrorKind::UnexpectedEof
    );
    let mut broken = TestStream::new();
    broken.append(reset.as_bytes());
    broken.fail_writes = true;
    assert_eq!(
        pil::serve(&mut broken, &mut Session::default())
            .unwrap_err()
            .kind(),
        io::ErrorKind::BrokenPipe
    );
}
