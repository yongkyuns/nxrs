use microduck::{Command, Controller, Sensors};
use microduck_pil::{
    self as pil, step_request,
    wire::{Decoder, Frame, RESET, STEP, STOP},
    Session, Status,
};
use std::io::{self, Read, Write};

fn status(frame: &Frame) -> u32 {
    u32::from_le_bytes(frame.payload()[..4].try_into().unwrap())
}
fn request(kind: u8, session: u32, step: u32) -> Frame {
    Frame::new(kind, session, step, &[]).unwrap()
}
fn reset(session: &mut Session, id: u32) {
    assert_eq!(
        status(&session.process(&request(RESET, id, 0)).0),
        Status::Ok as u32
    );
}

#[test]
fn real_controller_state_advances_once_and_reset_starts_a_new_episode() {
    let mut session = Session::default();
    let step = step_request(21, 0, &Sensors::default(), &Command::default());
    assert_eq!(status(&session.process(&step).0), Status::NoSession as u32);
    reset(&mut session, 21);
    let first = session.process(&step).0;
    assert_eq!(status(&first), Status::Ok as u32);
    assert_eq!(session.process(&step).0, first);
    assert_eq!(session.measurements().steps, 1);
    assert_eq!(session.measurements().duplicates, 1);
    let mut changed = Sensors::default();
    changed.gyro_rad_s[0] = 0.1;
    assert_eq!(
        status(
            &session
                .process(&step_request(21, 0, &changed, &Command::default()))
                .0
        ),
        Status::ConflictingDuplicate as u32
    );
    assert_eq!(
        status(&session.process(&request(RESET, 21, 0)).0),
        Status::BadSequence as u32
    );
    assert_eq!(
        status(
            &session
                .process(&step_request(21, 2, &changed, &Command::default()))
                .0
        ),
        Status::BadSequence as u32
    );
    // The direct controller sees exactly the accepted observations, once each.
    let mut reference = Controller::new();
    let expected = reference
        .step(&Sensors::default(), &Command::default())
        .unwrap();
    for (bytes, angle) in first.payload()[12..]
        .as_chunks::<4>()
        .0
        .iter()
        .zip(expected.position_rad)
    {
        assert_eq!(f32::from_le_bytes(*bytes), angle);
    }
    let next = step_request(21, 1, &changed, &Command::default());
    let second = session.process(&next).0;
    let expected = reference.step(&changed, &Command::default()).unwrap();
    for (bytes, angle) in second.payload()[12..]
        .as_chunks::<4>()
        .0
        .iter()
        .zip(expected.position_rad)
    {
        assert_eq!(f32::from_le_bytes(*bytes), angle);
    }
    reset(&mut session, 22);
    assert_eq!(
        status(&session.process(&next).0),
        Status::WrongSession as u32
    );
    let restarted = session
        .process(&step_request(
            22,
            0,
            &Sensors::default(),
            &Command::default(),
        ))
        .0;
    assert_eq!(&restarted.payload()[8..], &first.payload()[8..]);
}

#[test]
fn rejected_sensor_packet_does_not_advance_the_controller_or_sequence() {
    let mut session = Session::default();
    reset(&mut session, 42);
    let mut sensors = Sensors::default();
    sensors.joints.velocity_rad_s[9] = f32::NAN;
    assert_eq!(
        status(
            &session
                .process(&step_request(42, 0, &sensors, &Command::default()))
                .0
        ),
        Status::InvalidInput as u32
    );
    assert_eq!(session.measurements().steps, 0);
    let clean = step_request(42, 0, &Sensors::default(), &Command::default());
    assert_eq!(status(&session.process(&clean).0), Status::Ok as u32);
    assert!(session.process(&request(STOP, 42, 1)).1);
    assert_eq!(status(&session.process(&clean).0), Status::NoSession as u32);
}

#[test]
fn decoder_recovers_boot_text_crc_corruption_and_truncation() {
    let mut decoder = Decoder::default();
    let good = request(RESET, 0x12345678, 0);
    let mut broken = step_request(5, 9, &Sensors::default(), &Command::default())
        .as_bytes()
        .to_vec();
    broken[55] ^= 1;
    let mut stream = b"NuttShell\r\nnsh> MDP0".to_vec();
    stream.extend_from_slice(&broken);
    stream.extend_from_slice(&good.as_bytes()[..11]);
    stream.extend_from_slice(good.as_bytes());
    let frames: Vec<_> = stream
        .into_iter()
        .filter_map(|byte| decoder.push(byte))
        .collect();
    assert_eq!(frames, [good]);
    assert!(decoder.discarded_bytes() > 0);
    assert!(Frame::new(STEP, 1, 0, &[0; 189]).is_none());
}

#[test]
fn recovery_drains_complete_packets_inside_a_bad_long_candidate() {
    let mut decoder = Decoder::default();
    let long = step_request(1, 0, &Sensors::default(), &Command::default());
    let a = request(RESET, 2, 0);
    let b = request(STOP, 2, 0);
    let mut stream = long.as_bytes()[..16].to_vec();
    stream.extend_from_slice(a.as_bytes());
    stream.extend_from_slice(b.as_bytes());
    stream.resize(208, 0);
    let mut frames = Vec::new();
    for byte in stream {
        if let Some(frame) = decoder.push(byte) {
            frames.push(frame);
        }
        while let Some(frame) = decoder.take_frame() {
            frames.push(frame);
        }
    }
    assert_eq!(frames, [a, b]);
}

struct Stream {
    input: io::Cursor<Vec<u8>>,
    output: Vec<u8>,
    fragment: usize,
}
impl Read for Stream {
    fn read(&mut self, bytes: &mut [u8]) -> io::Result<usize> {
        let len = self.fragment.min(bytes.len());
        self.input.read(&mut bytes[..len])
    }
}
impl Write for Stream {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        let len = self.fragment.min(bytes.len());
        self.output.extend_from_slice(&bytes[..len]);
        Ok(len)
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

#[test]
fn full_server_handles_partial_io_and_acknowledges_stop_before_eof() {
    for fragment in [1, 7, 64, 256] {
        let packets = [
            request(RESET, 8, 0),
            step_request(8, 0, &Sensors::default(), &Command::default()),
            request(STOP, 8, 1),
        ];
        let input = packets
            .iter()
            .flat_map(|p| p.as_bytes().iter().copied())
            .collect();
        let mut stream = Stream {
            input: io::Cursor::new(input),
            output: Vec::new(),
            fragment,
        };
        let mut session = Session::default();
        pil::serve(&mut stream, &mut session).unwrap();
        let mut decoder = Decoder::default();
        let replies: Vec<_> = stream
            .output
            .into_iter()
            .filter_map(|b| decoder.push(b))
            .collect();
        assert_eq!(replies.len(), 3);
        for (reply, req) in replies.iter().zip(packets) {
            assert_eq!(
                (reply.kind(), reply.session(), reply.step(), status(reply)),
                (req.kind() | 0x80, 8, req.step(), 0)
            );
        }
        assert_eq!(session.measurements().steps, 1);
    }
}

#[test]
fn external_drive_overrides_usb_motion_and_duplicate_does_not_read_it_again() {
    let sensors = Sensors::default();
    let usb = Command {
        velocity: [-0.2, 0.0, 0.0],
        mouth_open: 1.0,
        ..Command::default()
    };
    let wireless = Command {
        velocity: [0.25, 0.0, 0.5],
        ..Command::default()
    };
    let step = step_request(9, 0, &sensors, &usb);
    let packets = [request(RESET, 9, 0), step, step, request(STOP, 9, 1)];
    let mut stream = Stream {
        input: io::Cursor::new(
            packets
                .iter()
                .flat_map(|packet| packet.as_bytes().iter().copied())
                .collect(),
        ),
        output: Vec::new(),
        fragment: 7,
    };
    let mut reads = 0;
    let mut session = Session::default();
    pil::serve_with_commands(&mut stream, &mut session, || {
        reads += 1;
        Some(wireless.velocity)
    })
    .unwrap();
    let mut decoder = Decoder::default();
    let replies: Vec<_> = stream
        .output
        .into_iter()
        .filter_map(|b| decoder.push(b))
        .collect();
    let mut expected = Session::default();
    reset(&mut expected, 9);
    let expected = expected.process(&step_request(9, 0, &sensors, &wireless)).0;
    assert_eq!(replies.len(), 4);
    assert_eq!(&replies[1].payload()[8..], &expected.payload()[8..]);
    assert_eq!(replies[1], replies[2]);
    assert_eq!(reads, 1);
}

#[test]
fn truncated_stream_fails_without_a_policy_step() {
    let mut stream = Stream {
        input: io::Cursor::new(b"MDP1".to_vec()),
        output: Vec::new(),
        fragment: 4,
    };
    let mut session = Session::default();
    assert_eq!(
        pil::serve(&mut stream, &mut session).unwrap_err().kind(),
        io::ErrorKind::UnexpectedEof
    );
    assert_eq!(session.measurements().steps, 0);
    assert!(stream.output.is_empty());
}

#[test]
fn device_transport_failure_returns_without_reopening_blocking_console_output() {
    // The unbound host console exercises the same USB failure arm as a
    // disconnected board. That arm must not fall back to stdout or stderr.
    let device = std::process::Command::new(env!("CARGO_BIN_EXE_microduck-pil"))
        .output()
        .unwrap();
    assert_eq!(device.status.code(), Some(1));
    assert!(device.stdout.is_empty());
    assert!(device.stderr.is_empty());

    // The explicitly selected process fixture can still explain EOF to its
    // parent through stderr, while stdout stays a binary-only channel.
    let process = std::process::Command::new(env!("CARGO_BIN_EXE_microduck-pil"))
        .arg("--stdio")
        .stdin(std::process::Stdio::null())
        .output()
        .unwrap();
    assert_eq!(process.status.code(), Some(1));
    assert!(process.stdout.is_empty());
    assert!(String::from_utf8(process.stderr)
        .unwrap()
        .contains("MICRODUCK_PIL_FAIL kind=UnexpectedEof"));
}
