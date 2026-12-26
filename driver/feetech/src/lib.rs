//! Feetech FT-SCS synchronous reads and HD-1910 position commands over a caller-owned byte stream.
#![forbid(unsafe_code)]

use std::io::{self, Read, Write};

pub const PRESENT_POSITION: u8 = 56;
const ACCELERATION: u8 = 41;
const BROADCAST: u8 = 0xfe;
const SYNC_READ: u8 = 0x82;
const SYNC_WRITE: u8 = 0x83;
const MAX_SERVOS: usize = 16;
const MAX_READ_BYTES: usize = 12;
pub const POSITION_COUNTS: u16 = 4096;

#[derive(Debug)]
pub enum Error {
    Io(io::Error),
    InvalidIds,
    InvalidTransfer,
    InvalidPosition(u16),
    UnexpectedReply,
    Checksum,
    Status { id: u8, code: u8 },
}

impl From<io::Error> for Error {
    fn from(error: io::Error) -> Self {
        Self::Io(error)
    }
}

/// A validated set of distinct device IDs in bus reply order.
pub struct Group<'a>(&'a [u8]);

impl<'a> Group<'a> {
    pub fn new(ids: &'a [u8]) -> Result<Self, Error> {
        if ids.is_empty()
            || ids.len() > MAX_SERVOS
            || ids
                .iter()
                .enumerate()
                .any(|(i, id)| *id >= BROADCAST || ids[..i].contains(id))
        {
            return Err(Error::InvalidIds);
        }
        Ok(Self(ids))
    }

    /// Outputs are in request order. Discard them if any reply fails.
    /// The stream must enforce a deadline and be discarded or resynchronized on failure.
    pub fn read<const WIDTH: usize>(
        &self,
        serial: &mut (impl Read + Write),
        address: u8,
        output: &mut [[u8; WIDTH]],
    ) -> Result<(), Error> {
        if !(1..=MAX_READ_BYTES).contains(&WIDTH)
            || output.len() != self.0.len()
            || usize::from(address) + WIDTH > 256
        {
            return Err(Error::InvalidTransfer);
        }
        let mut request = [0; 8 + MAX_SERVOS];
        let packet = &mut request[..8 + self.0.len()];
        packet[3..7].copy_from_slice(&[(self.0.len() + 4) as u8, SYNC_READ, address, WIDTH as u8]);
        packet[7..7 + self.0.len()].copy_from_slice(self.0);
        send(serial, packet)?;

        let mut reply = [0; 6 + MAX_READ_BYTES];
        for (&id, data) in self.0.iter().zip(output) {
            serial.read_exact(&mut reply[..5])?;
            if reply[..3] != [0xff, 0xff, id] || reply[3] as usize != WIDTH + 2 {
                return Err(Error::UnexpectedReply);
            }
            serial.read_exact(&mut reply[5..6 + WIDTH])?;
            if checksum(&reply[2..5 + WIDTH]) != reply[5 + WIDTH] {
                return Err(Error::Checksum);
            }
            let code = reply[4];
            if code != 0 {
                return Err(Error::Status { id, code });
            }
            data.copy_from_slice(&reply[5..5 + WIDTH]);
        }
        Ok(())
    }

    /// Send single-turn HD-1910 position goals in the seven-byte command block.
    /// Torque uses 0.1% units. Zero speed and acceleration select their maximum settings.
    /// Broadcast writes receive no acknowledgement.
    pub fn write_hd1910_positions(
        &self,
        serial: &mut impl Write,
        positions: &[u16],
        torque: u16,
    ) -> Result<(), Error> {
        if positions.len() != self.0.len() || !(1..=1000).contains(&torque) {
            return Err(Error::InvalidTransfer);
        }
        let mut request = [0; 8 + 8 * MAX_SERVOS];
        let packet = &mut request[..8 + 8 * positions.len()];
        let length = (packet.len() - 4) as u8;
        packet[3..7].copy_from_slice(&[length, SYNC_WRITE, ACCELERATION, 7]);
        let (entries, _) = packet[7..].as_chunks_mut::<8>();
        for ((entry, &id), &position) in entries.iter_mut().zip(self.0).zip(positions) {
            if position >= POSITION_COUNTS {
                return Err(Error::InvalidPosition(position));
            }
            entry[0] = id;
            entry[2..4].copy_from_slice(&position.to_le_bytes());
            entry[4..6].copy_from_slice(&torque.to_le_bytes());
        }
        send(serial, packet)
    }
}

fn send(serial: &mut impl Write, packet: &mut [u8]) -> Result<(), Error> {
    packet[..3].copy_from_slice(&[0xff, 0xff, BROADCAST]);
    let end = packet.len() - 1;
    packet[end] = checksum(&packet[2..end]);
    serial.write_all(packet)?;
    Ok(())
}

fn checksum(bytes: &[u8]) -> u8 {
    !bytes.iter().copied().fold(0u8, u8::wrapping_add)
}

pub struct JointFeedback {
    pub position: u16,
    pub speed: i16,
}

impl JointFeedback {
    pub fn from_registers([p0, p1, s0, s1]: [u8; 4]) -> Result<Self, Error> {
        let position = u16::from_le_bytes([p0, p1]);
        if position >= POSITION_COUNTS {
            return Err(Error::InvalidPosition(position));
        }
        let speed = i16::from_le_bytes([s0, s1]);
        let magnitude = speed & i16::MAX;
        Ok(Self {
            position,
            speed: if speed < 0 { -magnitude } else { magnitude },
        })
    }
}
