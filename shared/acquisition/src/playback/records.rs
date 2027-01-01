//! Version 1 little-endian format shared with prepare-sensor-playback.py.
use super::{Error, Recording};

const HEADER_BYTES: usize = 64;
const IMU_BYTES: usize = 28;
const GNSS_BYTES: usize = 64;

/// Validated header of the packed sensor recording.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Header {
    /// Number of motion records in the recording.
    pub imu_records: usize,
    /// Number of GNSS records in the recording.
    pub gnss_records: usize,
    /// Nominal IMU sampling interval in microseconds.
    pub imu_period_us: u32,
    /// Total recording duration in microseconds.
    pub duration_us: u32,
    /// Original recording start timestamp in microseconds.
    pub source_start_us: u64,
    gnss_offset: usize,
}

/// One decoded motion observation in source units.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ImuRecord {
    /// Capture offset from the recording start in microseconds.
    pub offset_us: u32,
    /// Angular velocity in radians per second in sensor axes.
    pub gyro_rps: [f32; 3],
    /// Acceleration in metres per second squared in sensor axes.
    pub accel_mps2: [f32; 3],
}

/// One decoded GNSS solution with position, velocity and uncertainty.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GnssRecord {
    /// Capture offset from the recording start in microseconds.
    pub offset_us: u32,
    /// WGS84 latitude in decimal degrees.
    pub latitude_deg: f64,
    /// WGS84 longitude in decimal degrees.
    pub longitude_deg: f64,
    /// Altitude above the WGS84 ellipsoid in metres.
    pub altitude_m: f64,
    /// North, east and down velocity in metres per second.
    pub velocity_ned_mps: [f32; 3],
    /// Position uncertainty along the three recorded axes in metres.
    pub position_std_m: [f32; 3],
    /// Velocity standard deviations along the three recorded axes in metres per second.
    pub velocity_std_mps: [f32; 3],
}

impl Recording {
    /// Decode and validate the indexed motion record and its timing.
    pub fn imu(&self, index: usize) -> Result<ImuRecord, Error> {
        let header = self.header()?;
        if index >= header.imu_records {
            return Err(Error::InvalidData);
        }
        let offset = HEADER_BYTES + index * IMU_BYTES;
        let record = ImuRecord {
            offset_us: u32_at(self.bytes, offset)?,
            gyro_rps: vector_at(self.bytes, offset + 4)?,
            accel_mps2: vector_at(self.bytes, offset + 16)?,
        };
        if index > 0 {
            let previous = u32_at(self.bytes, offset - IMU_BYTES)?;
            let interval = record
                .offset_us
                .checked_sub(previous)
                .filter(|interval| *interval > 0)
                .ok_or(Error::InvalidData)?;
            if interval.abs_diff(header.imu_period_us) > 1 {
                return Err(Error::InvalidData);
            }
        }
        if record.offset_us > header.duration_us
            || !record
                .gyro_rps
                .iter()
                .chain(&record.accel_mps2)
                .all(|x| x.is_finite())
        {
            return Err(Error::InvalidData);
        }
        Ok(record)
    }

    /// Decode and validate the indexed GNSS record.
    pub fn gnss(&self, index: usize) -> Result<GnssRecord, Error> {
        let header = self.header()?;
        if index >= header.gnss_records {
            return Err(Error::InvalidData);
        }
        let offset = header.gnss_offset + index * GNSS_BYTES;
        let record = GnssRecord {
            offset_us: u32_at(self.bytes, offset)?,
            latitude_deg: f64::from_le_bytes(bytes_at(self.bytes, offset + 4)?),
            longitude_deg: f64::from_le_bytes(bytes_at(self.bytes, offset + 12)?),
            altitude_m: f64::from_le_bytes(bytes_at(self.bytes, offset + 20)?),
            velocity_ned_mps: vector_at(self.bytes, offset + 28)?,
            position_std_m: vector_at(self.bytes, offset + 40)?,
            velocity_std_mps: vector_at(self.bytes, offset + 52)?,
        };
        if record.offset_us > header.duration_us
            || !record.latitude_deg.is_finite()
            || !(-90.0..=90.0).contains(&record.latitude_deg)
            || !record.longitude_deg.is_finite()
            || !(-180.0..=180.0).contains(&record.longitude_deg)
            || !record.altitude_m.is_finite()
            || !record.velocity_ned_mps.iter().all(|x| x.is_finite())
            || !record
                .position_std_m
                .iter()
                .chain(&record.velocity_std_mps)
                .all(|x| x.is_finite() && *x > 0.0)
            || (index > 0 && record.offset_us <= u32_at(self.bytes, offset - GNSS_BYTES)?)
        {
            return Err(Error::InvalidData);
        }
        Ok(record)
    }

    /// Validate layout and exact extent without scanning the recording.
    /// Each record is validated when its worker reaches it.
    pub fn header(&self) -> Result<Header, Error> {
        let bytes = self.bytes;
        if !(1..=2).contains(&self.imu_count)
            || bytes.get(..8) != Some(b"NXRSPL01")
            || u16_at(bytes, 8)? != 1
            || usize::from(u16_at(bytes, 10)?) != HEADER_BYTES
            || u32_at(bytes, 12)? != 0
            || u32_at(bytes, 28)? != IMU_BYTES as u32
            || u32_at(bytes, 32)? != GNSS_BYTES as u32
            || u64_at(bytes, 48)? != HEADER_BYTES as u64
        {
            return Err(Error::InvalidData);
        }
        let imu_records = usize::try_from(u32_at(bytes, 16)?).map_err(|_| Error::InvalidData)?;
        let gnss_records = usize::try_from(u32_at(bytes, 20)?).map_err(|_| Error::InvalidData)?;
        let imu_period_us = u32_at(bytes, 24)?;
        let duration_us = u32_at(bytes, 36)?;
        let source_start_us = u64_at(bytes, 40)?;
        let gnss_offset = usize::try_from(u64_at(bytes, 56)?).map_err(|_| Error::InvalidData)?;
        let expected_gnss = imu_records
            .checked_mul(IMU_BYTES)
            .and_then(|n| n.checked_add(HEADER_BYTES))
            .ok_or(Error::InvalidData)?;
        let expected_end = gnss_records
            .checked_mul(GNSS_BYTES)
            .and_then(|n| n.checked_add(expected_gnss))
            .ok_or(Error::InvalidData)?;
        if imu_records == 0
            || gnss_records == 0
            || imu_period_us == 0
            || imu_period_us > 1_000_000
            || duration_us == 0
            || source_start_us
                .checked_add(u64::from(duration_us))
                .is_none()
            || gnss_offset != expected_gnss
            || bytes.len() != expected_end
        {
            return Err(Error::InvalidData);
        }
        Ok(Header {
            imu_records,
            gnss_records,
            imu_period_us,
            duration_us,
            source_start_us,
            gnss_offset,
        })
    }
}

fn bytes_at<const N: usize>(bytes: &[u8], offset: usize) -> Result<[u8; N], Error> {
    bytes
        .get(offset..offset.checked_add(N).ok_or(Error::InvalidData)?)
        .and_then(|value| value.try_into().ok())
        .ok_or(Error::InvalidData)
}
fn u16_at(bytes: &[u8], offset: usize) -> Result<u16, Error> {
    Ok(u16::from_le_bytes(bytes_at(bytes, offset)?))
}
fn u32_at(bytes: &[u8], offset: usize) -> Result<u32, Error> {
    Ok(u32::from_le_bytes(bytes_at(bytes, offset)?))
}
fn u64_at(bytes: &[u8], offset: usize) -> Result<u64, Error> {
    Ok(u64::from_le_bytes(bytes_at(bytes, offset)?))
}
fn vector_at(bytes: &[u8], offset: usize) -> Result<[f32; 3], Error> {
    Ok([
        f32::from_le_bytes(bytes_at(bytes, offset)?),
        f32::from_le_bytes(bytes_at(bytes, offset + 4)?),
        f32::from_le_bytes(bytes_at(bytes, offset + 8)?),
    ])
}
