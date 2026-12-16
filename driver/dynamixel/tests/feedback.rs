use nxrs_dynamixel::{
    write_xl330_positions, Error as FeedbackError, FeedbackRead, JointFeedback, FEEDBACK_ADDRESS,
    FEEDBACK_BYTES,
};
use std::io::{self, Read, Write};

// ROBOTIS e-Manual Fast Sync Read example for IDs 3, 7 and 4, address 132.
const ROBOTIS_REQUEST: &[u8] = &[
    0xff, 0xff, 0xfd, 0, 0xfe, 10, 0, 0x8a, 0x84, 0, 4, 0, 3, 7, 4, 0x20, 0xf2,
];
const ROBOTIS_REPLY: &[u8] = &[
    0xff, 0xff, 0xfd, 0, 0xfe, 25, 0, 0x55, 0, 3, 0xa6, 0, 0, 0, 0x84, 0x08, 0, 7, 0x1f, 0x08, 0,
    0, 0x16, 0xca, 0, 4, 0xff, 0x03, 0, 0, 0xd1, 0x9e,
];

// Synthetic Microduck reply with an unstuffed FF FF FD FD sequence in the
// IMU data and a signed negative XL330 velocity. CRCs generated with 0x8005.
const FEEDBACK: [u8; 40] = [
    0xff, 0xff, 0xfd, 0, 0xfe, 33, 0, 0x55, 0, 200, 0xff, 0xff, 0xfd, 0xfd, 1, 2, 3, 4, 5, 6, 7, 8,
    0xae, 0x5b, 0, 11, 0xfe, 0xff, 2, 0, 0xf0, 0xff, 0xff, 0xff, 0xf7, 7, 0, 0, 0xfd, 0xcf,
];

#[derive(Default)]
struct Link<'a> {
    reply: &'a [u8],
    sent: Vec<u8>,
}

impl Read for Link<'_> {
    fn read(&mut self, bytes: &mut [u8]) -> io::Result<usize> {
        let count = bytes.len().min(3);
        self.reply.read(&mut bytes[..count])
    }
}

impl Write for Link<'_> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        let count = bytes.len().min(2);
        self.sent.write(&bytes[..count])
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

#[test]
fn exchanges_the_robotis_example_over_partial_io() {
    let mut link = Link {
        reply: ROBOTIS_REPLY,
        ..Link::default()
    };
    let mut blocks = [[0; 4]; 3];
    FeedbackRead::new(132, &[3, 7, 4])
        .unwrap()
        .read(&mut link, &mut blocks)
        .unwrap();
    assert_eq!(link.sent, ROBOTIS_REQUEST);
    assert_eq!(blocks.map(u32::from_le_bytes), [166, 2079, 1023]);
}

#[test]
fn writes_the_robotis_positions_example_and_rejects_an_out_of_range_goal() {
    let mut link = Link::default();
    assert!(matches!(
        write_xl330_positions(&mut link, &[1, 2], &[150, 4096]),
        Err(FeedbackError::InvalidTargets)
    ));
    assert!(link.sent.is_empty());
    write_xl330_positions(&mut link, &[1, 2], &[150, 170]).unwrap();
    assert_eq!(
        link.sent,
        [
            0xff, 0xff, 0xfd, 0, 0xfe, 17, 0, 0x83, 116, 0, 4, 0, 1, 150, 0, 0, 0, 2, 170, 0, 0, 0,
            0x82, 0x87
        ]
    );
}

#[test]
fn reads_imu_and_joint_blocks_without_eating_header_like_data() {
    let mut link = Link {
        reply: &FEEDBACK,
        ..Link::default()
    };
    let mut blocks = [[0; FEEDBACK_BYTES]; 2];
    FeedbackRead::new(FEEDBACK_ADDRESS, &[200, 11])
        .unwrap()
        .read(&mut link, &mut blocks)
        .unwrap();
    assert_eq!(&link.sent[7..14], &[0x8a, 124, 0, 12, 0, 200, 11]);
    assert_eq!(&blocks[0][..4], &[0xff, 0xff, 0xfd, 0xfd]);
    assert_eq!(
        JointFeedback::from_xl330(&blocks[1]),
        JointFeedback {
            velocity: -16,
            position: 2039
        }
    );
}

#[test]
fn rejects_invalid_lengths_crc_device_order_and_alert_without_publishing() {
    let read = FeedbackRead::new(FEEDBACK_ADDRESS, &[200, 11]).unwrap();
    let mut corrupted = FEEDBACK;
    corrupted[15] ^= 1;
    let mut wrong_length = FEEDBACK;
    wrong_length[5] += 1;
    let mut wrong_device = FEEDBACK;
    wrong_device[25] = 12;
    wrong_device[38..].copy_from_slice(&[0x7b, 0xb1]);
    let mut alert = FEEDBACK;
    alert[24] = 0x80;
    alert[38..].copy_from_slice(&[0x7e, 0xcf]);

    for (index, reply) in [
        &corrupted[..],
        &wrong_length,
        &wrong_device,
        &alert,
        &FEEDBACK[..FEEDBACK.len() - 1],
    ]
    .into_iter()
    .enumerate()
    {
        let mut link = Link {
            reply,
            ..Link::default()
        };
        let mut blocks = [[0xaa; FEEDBACK_BYTES]; 2];
        let result = read.read(&mut link, &mut blocks);
        assert_eq!(blocks, [[0xaa; FEEDBACK_BYTES]; 2]);
        assert!(match (index, result) {
            (0, Err(FeedbackError::Packet(_))) => true,
            (1 | 2, Err(FeedbackError::UnexpectedReply)) => true,
            (
                3,
                Err(FeedbackError::Device {
                    id: 11,
                    status: 0x80,
                }),
            ) => true,
            (4, Err(FeedbackError::Io(error))) => error.kind() == io::ErrorKind::UnexpectedEof,
            _ => false,
        });
    }
    for ids in [&[][..], &[11, 11], &[254], &[11; 17]] {
        assert!(matches!(
            FeedbackRead::<12>::new(124, ids),
            Err(FeedbackError::InvalidIds)
        ));
    }
}
