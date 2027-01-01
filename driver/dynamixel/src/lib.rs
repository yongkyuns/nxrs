//! Bounded Dynamixel Protocol 2 transactions over a caller-owned byte stream.
//!
//! Use [`FeedbackRead`] for bounded group reads and
//! [`write_xl330_positions`] for group position commands. Provide a byte
//! stream with the required serial settings and a bounded read strategy.
//! The caller owns access to the half-duplex bus and link turnaround.
#![forbid(unsafe_code)]

use dynamixel_rs::{
    commands::multi::{FastSyncRead, SyncWrite},
    packet::Packet,
};
use std::io::{self, Read, Write};

/// Maximum number of devices in a group transaction.
pub const MAX_DEVICES: usize = 16;
/// Number of bytes in the XL330 feedback window.
pub const FEEDBACK_BYTES: usize = 12;
/// Start address of the XL330 feedback window.
pub const FEEDBACK_ADDRESS: u16 = 124;
const PREFIX_BYTES: usize = 8;
const DEVICE_BYTES: usize = FEEDBACK_BYTES + 4;

/// Failures of a Dynamixel group transaction.
#[derive(Debug)]
pub enum Error {
    /// The device list is empty, too long, contains duplicates, or includes an invalid ID.
    InvalidIds,
    /// The requested read width is outside the supported feedback block.
    InvalidBlockWidth,
    /// Output storage does not contain one block per requested device.
    InvalidOutputLength,
    /// The requested position targets are invalid.
    InvalidTargets,
    /// Serial stream I/O failed.
    Io(io::Error),
    /// Protocol packet construction or parsing failed.
    Packet(dynamixel_rs::error::Error),
    /// The received packet does not match the outstanding request.
    UnexpectedReply,
    /// A servo reported a nonzero device status.
    Device {
        /// Servo ID in the failing reply.
        id: u8,
        /// Native status byte reported by the servo.
        status: u8,
    },
}

/// Read one block per ID in one Fast Sync Read. The maximum width is twelve
/// bytes, enough for the XL330 feedback window at address 124. Microduck's
/// bus-mounted IMU uses that same window for gyro and orientation data.
pub struct FeedbackRead<'a, const WIDTH: usize = FEEDBACK_BYTES> {
    ids: &'a [u8],
    request: [u8; 14 + MAX_DEVICES],
    request_len: usize,
}

impl<'a, const WIDTH: usize> FeedbackRead<'a, WIDTH> {
    /// Validate the read width and IDs and build the reusable Fast Sync Read request.
    pub fn new(address: u16, ids: &'a [u8]) -> Result<Self, Error> {
        if WIDTH == 0 || WIDTH > FEEDBACK_BYTES {
            return Err(Error::InvalidBlockWidth);
        }
        validate_ids(ids)?;
        let mut request = [0; 14 + MAX_DEVICES];
        let request_len = FastSyncRead::new(address, WIDTH as u16, ids.iter().copied())
            .build(&mut request)
            .map_err(Error::Packet)?;
        Ok(Self {
            ids,
            request,
            request_len,
        })
    }

    /// The stream owns half-duplex turnaround and the absolute I/O deadline.
    /// On any I/O or reply failure, retire or resynchronize the stream before
    /// submitting another request. Status packets have no transaction ID.
    /// The output is updated only after validating every device.
    pub fn read(
        &self,
        stream: &mut (impl Read + Write),
        output: &mut [[u8; WIDTH]],
    ) -> Result<(), Error> {
        if output.len() != self.ids.len() {
            return Err(Error::InvalidOutputLength);
        }

        stream
            .write_all(&self.request[..self.request_len])
            .and_then(|()| stream.flush())
            .map_err(Error::Io)?;

        let record_bytes = WIDTH + 4;
        let total = PREFIX_BYTES + self.ids.len() * record_bytes;
        let mut response = [0; PREFIX_BYTES + MAX_DEVICES * DEVICE_BYTES];
        stream
            .read_exact(&mut response[..PREFIX_BYTES])
            .map_err(Error::Io)?;
        let length = u16::from_le_bytes([response[5], response[6]]) as usize;
        if response[..5] != [0xff, 0xff, 0xfd, 0, 0xfe]
            || length != total - 7
            || response[7] != 0x55
        {
            return Err(Error::UnexpectedReply);
        }
        stream
            .read_exact(&mut response[PREFIX_BYTES..total])
            .map_err(Error::Io)?;
        Packet::parse(&response[..total]).map_err(Error::Packet)?;

        // Fast Sync Read status data is not byte-stuffed. Each device adds its
        // status, ID, data and CRC to the shared reply. The final CRC covers it.
        let records = response[PREFIX_BYTES..total].chunks_exact(record_bytes);
        for (&id, record) in self.ids.iter().zip(records.clone()) {
            if record[1] != id {
                return Err(Error::UnexpectedReply);
            }
            if record[0] != 0 {
                return Err(Error::Device {
                    id,
                    status: record[0],
                });
            }
        }
        for (block, record) in output.iter_mut().zip(records) {
            block.copy_from_slice(&record[2..2 + WIDTH]);
        }
        Ok(())
    }
}

/// Send single-turn XL330 Goal Position counts in one broadcast Sync Write.
/// Success means the stream accepted the frame. Broadcast writes have no status
/// reply, so transmission and application depend on the bus.
pub fn write_xl330_positions(
    stream: &mut impl Write,
    ids: &[u8],
    positions: &[u16],
) -> Result<(), Error> {
    validate_ids(ids)?;
    if positions.len() != ids.len() || positions.iter().any(|&value| value > 4095) {
        return Err(Error::InvalidTargets);
    }
    let entries = ids
        .iter()
        .zip(positions)
        .map(|(&id, &position)| (id, u32::from(position).to_le_bytes()));
    // A valid ID and a 12-bit position cannot contain the reserved header sequence.
    let mut request = [0; 14 + MAX_DEVICES * 5];
    let len = SyncWrite::new(116, 4, entries)
        .build(&mut request)
        .map_err(Error::Packet)?;
    stream
        .write_all(&request[..len])
        .and_then(|()| stream.flush())
        .map_err(Error::Io)
}

fn validate_ids(ids: &[u8]) -> Result<(), Error> {
    if ids.is_empty()
        || ids.len() > MAX_DEVICES
        || ids
            .iter()
            .enumerate()
            .any(|(index, id)| *id > 252 || ids[..index].contains(id))
    {
        return Err(Error::InvalidIds);
    }
    Ok(())
}

/// XL330 raw feedback. Position and velocity remain in the motor's units so
/// calibration and joint direction can be selected by the robot.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct JointFeedback {
    /// Signed position in the motor's native counts.
    pub position: i32,
    /// Signed velocity in the motor's native units.
    pub velocity: i32,
}

impl JointFeedback {
    /// Decode the little-endian XL330 position and velocity registers in a validated feedback
    /// block.
    pub fn from_xl330(block: &[u8; FEEDBACK_BYTES]) -> Self {
        Self {
            position: i32::from_le_bytes([block[8], block[9], block[10], block[11]]),
            velocity: i32::from_le_bytes([block[4], block[5], block[6], block[7]]),
        }
    }
}
