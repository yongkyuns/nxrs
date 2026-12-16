use nxrs_feetech::{Error, Group, JointFeedback, PRESENT_POSITION};
use std::io::{self, Read, Write};

struct Wire<'a> {
    replies: &'a [u8],
    written: Vec<u8>,
}

impl Read for Wire<'_> {
    fn read(&mut self, dest: &mut [u8]) -> io::Result<usize> {
        let size = dest.len().min(3);
        self.replies.read(&mut dest[..size])
    }
}

impl Write for Wire<'_> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        let count = bytes.len().min(3);
        self.written.extend_from_slice(&bytes[..count]);
        Ok(count)
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

// Feetech FT-SCS manual, example 8.
const REPLIES: [u8; 28] = [
    0xff, 0xff, 1, 0x0a, 0, 0, 8, 0, 0, 0, 0, 0x79, 0x1e, 0x55, 0xff, 0xff, 2, 0x0a, 0, 0xff, 7, 0,
    0, 0, 0, 0x77, 0x23, 0x53,
];

#[test]
fn sync_read_matches_vendor_example_and_rejects_invalid_replies() {
    let group = Group::new(&[1, 2]).unwrap();
    let mut wire = Wire {
        replies: &REPLIES,
        written: Vec::new(),
    };
    let mut data = [[0; 8]; 2];
    group.read(&mut wire, PRESENT_POSITION, &mut data).unwrap();
    assert_eq!(
        wire.written,
        [0xff, 0xff, 0xfe, 6, 0x82, 0x38, 8, 1, 2, 0x36]
    );
    assert_eq!(data[0], [0, 8, 0, 0, 0, 0, 0x79, 0x1e]);
    assert_eq!(data[1], [0xff, 7, 0, 0, 0, 0, 0x77, 0x23]);

    let mut replies = REPLIES;
    replies[27] ^= 1;
    wire.replies = &replies;
    assert!(matches!(
        group.read(&mut wire, PRESENT_POSITION, &mut data),
        Err(Error::Checksum)
    ));

    wire.replies = &REPLIES[14..];
    assert!(matches!(
        group.read(&mut wire, PRESENT_POSITION, &mut data),
        Err(Error::UnexpectedReply)
    ));

    wire.replies = &REPLIES[..25];
    assert!(
        matches!(group.read(&mut wire, PRESENT_POSITION, &mut data), Err(Error::Io(error)) if error.kind() == io::ErrorKind::UnexpectedEof)
    );

    let mut alarm = REPLIES;
    alarm[4] = 0x20;
    alarm[13] -= 0x20;
    wire.replies = &alarm;
    assert!(matches!(
        group.read(&mut wire, PRESENT_POSITION, &mut data),
        Err(Error::Status { id: 1, code: 0x20 })
    ));
}

#[test]
fn hd1910_position_block_carries_goal_torque_and_validates_before_writing() {
    let group = Group::new(&[1]).unwrap();
    let mut wire = Wire {
        replies: &[],
        written: Vec::new(),
    };
    assert!(matches!(Group::new(&[1, 1]), Err(Error::InvalidIds)));
    assert!(matches!(
        group.write_hd1910_positions(&mut wire, &[4096], 980),
        Err(Error::InvalidPosition(4096))
    ));
    assert!(matches!(
        group.write_hd1910_positions(&mut wire, &[0x234], 0),
        Err(Error::InvalidTransfer)
    ));
    assert!(wire.written.is_empty());
    group
        .write_hd1910_positions(&mut wire, &[0x234], 980)
        .unwrap();
    assert_eq!(
        wire.written,
        [0xff, 0xff, 0xfe, 0x0c, 0x83, 41, 7, 1, 0, 0x34, 2, 0xd4, 3, 0, 0, 0x34,]
    );
    let feedback = JointFeedback::from_registers([0x34, 2, 0x25, 0x80]).unwrap();
    assert_eq!((feedback.position, feedback.speed), (0x234, -37));
}
