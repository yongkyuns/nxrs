//! Reusable BMI270 protocol driver. No OS, device paths or service scheduling.
//!
//! Use [`Bmi270`] over embedded-hal I²C or [`Bmi270Spi`] over SPI.
//! Supply a delay implementation for initialization and choose a supported
//! [`Config`]. Device operations run synchronously. The normalized
//! `peripheral::imu::Imu` contract exposes paired measurements, including
//! FIFO drains and optional die temperature; scheduling and delivery are
//! responsibilities of the consuming HAL.
#![forbid(unsafe_code)]

mod imu;

use bmi2::types::*;
mod transport;
use transport::Registers;
pub use transport::{I2cBus, SpiBus};

use embedded_hal::{delay::DelayNs, i2c::I2c, spi::SpiDevice};

// Largest even payload that fits the existing 64-byte I2C write adapter,
// including the register byte. Also fits the SPI transaction buffer.
const CONFIG_CHUNK: usize = 62;
const FRAME_BYTES: u16 = 12;
const SENSOR_TIME_MASK: u32 = (1 << 24) - 1;
const SENSOR_TICKS_PER_SECOND: u32 = 25_600;
// One complete frame is enough to raise a FIFO watermark interrupt.
const WATERMARK_BYTES: u16 = FRAME_BYTES;
/// BMI270 device using an I²C register transport.
pub type Bmi270<B, D> = Device<I2cBus<B>, D>;
/// BMI270 device using an SPI register transport.
pub type Bmi270Spi<S, D> = Device<SpiBus<S>, D>;

/// Configured BMI270 and its owned register transport and delay provider.
pub struct Device<T, D> {
    io: T,
    delay: D,
    config: Config,
    reference_enabled: bool,
    last_sample: Option<(u32, u64)>,
}

/// Sensor-specific acquisition settings. Defaults preserve the established HAL behavior.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Config {
    /// Paired accelerometer and gyroscope output data rate.
    pub rate: Rate,
    /// Accelerometer full-scale range.
    pub accel_range: AccelRange,
    /// Gyroscope full-scale range.
    pub gyro_range: GyroRange,
}

impl Config {
    fn counts_scale(self) -> [f32; 2] {
        [
            9.80665 * self.accel_range.full_scale_g() / 32768.0,
            core::f32::consts::PI / 180.0 * self.gyro_range.full_scale_dps() / 32768.0,
        ]
    }
}

impl Default for Config {
    fn default() -> Self {
        Self {
            rate: Rate::Hz100,
            accel_range: AccelRange::G4,
            gyro_range: GyroRange::Dps2000,
        }
    }
}

/// Supported paired output data rates.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Rate {
    /// Nominal 25 Hz sampling.
    Hz25,
    /// Nominal 50 Hz sampling.
    Hz50,
    /// 100 Hz sampling.
    Hz100,
    /// 200 Hz sampling.
    Hz200,
}

impl Rate {
    /// Paired accelerometer/gyroscope rates supported by this driver's FIFO setup.
    pub const SUPPORTED: [Self; 4] = [Self::Hz25, Self::Hz50, Self::Hz100, Self::Hz200];

    /// Return the nominal output data rate in millihertz.
    pub const fn milli_hz(self) -> u32 {
        match self {
            Self::Hz25 => 25_000,
            Self::Hz50 => 50_000,
            Self::Hz100 => 100_000,
            Self::Hz200 => 200_000,
        }
    }

    const fn odr(self) -> Odr {
        match self {
            Self::Hz25 => Odr::Odr25,
            Self::Hz50 => Odr::Odr50,
            Self::Hz100 => Odr::Odr100,
            Self::Hz200 => Odr::Odr200,
        }
    }
}

/// Accelerometer full-scale settings in standard gravity units.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AccelRange {
    /// ±2 g.
    G2,
    /// ±4 g.
    G4,
    /// ±8 g.
    G8,
    /// ±16 g.
    G16,
}

impl AccelRange {
    /// Resolve an exact full scale in multiples of standard gravity.
    pub const fn from_g(value: u16) -> Option<Self> {
        match value {
            2 => Some(Self::G2),
            4 => Some(Self::G4),
            8 => Some(Self::G8),
            16 => Some(Self::G16),
            _ => None,
        }
    }

    const fn register(self) -> AccRange {
        match self {
            Self::G2 => AccRange::Range2g,
            Self::G4 => AccRange::Range4g,
            Self::G8 => AccRange::Range8g,
            Self::G16 => AccRange::Range16g,
        }
    }

    const fn full_scale_g(self) -> f32 {
        match self {
            Self::G2 => 2.0,
            Self::G4 => 4.0,
            Self::G8 => 8.0,
            Self::G16 => 16.0,
        }
    }
}

/// Gyroscope full-scale settings in degrees per second.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GyroRange {
    /// ±125 degrees per second.
    Dps125,
    /// ±250 degrees per second.
    Dps250,
    /// ±500 degrees per second.
    Dps500,
    /// ±1,000 degrees per second.
    Dps1000,
    /// ±2,000 degrees per second.
    Dps2000,
}

impl GyroRange {
    /// Resolve an exact full scale in degrees per second.
    pub const fn from_dps(value: u16) -> Option<Self> {
        match value {
            125 => Some(Self::Dps125),
            250 => Some(Self::Dps250),
            500 => Some(Self::Dps500),
            1000 => Some(Self::Dps1000),
            2000 => Some(Self::Dps2000),
            _ => None,
        }
    }

    const fn register(self) -> GyrRangeVal {
        match self {
            Self::Dps125 => GyrRangeVal::Range125,
            Self::Dps250 => GyrRangeVal::Range250,
            Self::Dps500 => GyrRangeVal::Range500,
            Self::Dps1000 => GyrRangeVal::Range1000,
            Self::Dps2000 => GyrRangeVal::Range2000,
        }
    }

    const fn full_scale_dps(self) -> f32 {
        match self {
            Self::Dps125 => 125.0,
            Self::Dps250 => 250.0,
            Self::Dps500 => 500.0,
            Self::Dps1000 => 1000.0,
            Self::Dps2000 => 2000.0,
        }
    }
}

/// Failures from BMI270 protocol operations, independent of any capability HAL.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    /// Register transport failed.
    Bus,
    /// Configuration or sensor data is invalid.
    InvalidData,
    /// The sensor failed to become ready within its initialization limit.
    Timeout,
    /// The FIFO length and sensor clock could not be read in the same slot.
    UnstableSnapshot,
    /// The FIFO overflowed or continuity was lost.
    Overflow,
}

/// One decoded physical observation, without host timing or delivery metadata.
pub use peripheral::imu::Measurement as Sample;

impl<B: I2c, D: DelayNs> Bmi270<B, D> {
    /// Initialize the I²C device using the default sensor settings.
    pub fn open(bus: B, address: u8, delay: D) -> Result<Self, Error> {
        Self::open_configured(bus, address, delay, Config::default())
    }
    /// Initialize the I²C device at the supplied address with the requested settings.
    pub fn open_configured(bus: B, address: u8, delay: D, config: Config) -> Result<Self, Error> {
        Self::from_interface(I2cBus::new(bus, address)?, delay, config)
    }
}
impl<S: SpiDevice, D: DelayNs> Bmi270Spi<S, D> {
    /// Initialize the selected SPI device with the requested settings.
    pub fn open_spi(device: S, delay: D, config: Config) -> Result<Self, Error> {
        Self::from_interface(SpiBus::new(device), delay, config)
    }
}
impl<T: Registers, D: DelayNs> Device<T, D> {
    /// Initialize the sensor through a register interface and hardware delay provider.
    pub fn from_interface(io: T, delay: D, config: Config) -> Result<Self, Error> {
        let mut sensor = Self {
            io,
            delay,
            config,
            reference_enabled: false,
            last_sample: None,
        };
        sensor.initialize()?;
        Ok(sensor)
    }
    fn write(&mut self, register: u8, bytes: &[u8]) -> Result<(), Error> {
        // Both interfaces require the normal-mode register synchronization gap.
        self.write_with_delay(register, bytes, 2)
    }
    fn write_with_delay(&mut self, register: u8, bytes: &[u8], delay_us: u32) -> Result<(), Error> {
        let result = self.io.write(register, bytes);
        // Even a failed transaction may have written data to the sensor.
        self.delay.delay_us(delay_us);
        result
    }
    fn write_reg(&mut self, register: u8, value: u8) -> Result<(), Error> {
        self.write(register, &[value])
    }
    fn initialize(&mut self) -> Result<(), Error> {
        self.io.initialize()?;
        if self.io.read_reg(0)? != 0x24 {
            return Err(Error::InvalidData);
        }
        self.write_with_delay(0x7e, &[0xb6], 2_000)?;
        self.io.initialize()?; // Soft reset also resets SPI selection.
        let power = self.io.read_reg(0x7c)? & !1;
        self.write_with_delay(0x7c, &[power], 450)?;
        self.write_reg(0x59, 0)?;
        // Keep the pinned Bosch image and bounded, even-sized chunks. Wire
        // framing is ours; bmi2 0.1.2's SPI read/write framing is not used.
        for (index, chunk) in bmi2::config::BMI270_CONFIG_FILE
            .chunks(CONFIG_CHUNK)
            .enumerate()
        {
            let word = (index * CONFIG_CHUNK / 2) as u16;
            self.write(0x5b, &[(word & 0x0f) as u8, (word >> 4) as u8])?;
            self.write(0x5e, chunk)?;
        }
        self.write_with_delay(0x59, &[1], 20_000)?;
        if self.io.read_reg(0x21)? != 1 {
            return Err(Error::InvalidData);
        }
        let config = self.config;
        for (register, value) in [
            (0x41, config.accel_range.register() as u8),
            (0x43, config.gyro_range.register() as u8 | 0x08),
            (
                0x40,
                AccConf {
                    odr: config.rate.odr(),
                    bwp: AccBwp::NormAvg4,
                    filter_perf: PerfMode::Perf,
                }
                .to_reg(),
            ),
            (
                0x42,
                GyrConf {
                    odr: config.rate.odr(),
                    bwp: GyrBwp::Norm,
                    noise_perf: PerfMode::Perf,
                    filter_perf: PerfMode::Perf,
                }
                .to_reg(),
            ),
        ] {
            self.write_reg(register, value)?;
        }
        let result = self.start_sampling();
        if result.is_err() {
            // Power may have been enabled even if the transfer reported an error.
            // Attempt shutdown before returning the initiating failure.
            let _ = self.stop();
        }
        result
    }

    fn start_sampling(&mut self) -> Result<(), Error> {
        self.write_reg(0x7d, 0x06)?;
        let mut ready = false;
        for _ in 0..100 {
            if self.io.read_reg(0x03)? & 0xc0 == 0xc0 {
                ready = true;
                break;
            }
            self.delay.delay_ms(1);
        }
        if !ready {
            return Err(Error::Timeout);
        }
        for (register, value) in [
            (0x45, 0x88),
            (0x48, 1),
            (0x49, 0xc0),
            (0x46, WATERMARK_BYTES as u8),
            (0x47, (WATERMARK_BYTES >> 8) as u8),
            (0x7e, 0xb0),
            (0x55, 0),
            (0x53, 0x0a),
            (0x58, 0x0b),
        ] {
            self.write_reg(register, value)?;
        }
        let config = self.config;
        for (register, expected, mask) in [
            (0x40, config.rate.odr() as u8, 0x0f),
            (0x42, config.rate.odr() as u8, 0x0f),
            (0x41, config.accel_range.register() as u8, 0x03),
            (0x43, config.gyro_range.register() as u8 | 0x08, 0x0f),
            (0x45, 0x88, 0xff),
            (0x46, WATERMARK_BYTES as u8, 0xff),
            (0x47, (WATERMARK_BYTES >> 8) as u8, 0xff),
            (0x48, 1, 0xff),
            (0x49, 0xc0, 0xff),
            (0x53, 0x0a, 0xff),
            (0x55, 0, 1),
            (0x58, 0x0b, 0xff),
        ] {
            if self.io.read_reg(register)? & mask != expected {
                return Err(Error::InvalidData);
            }
        }
        Ok(())
    }

    /// Route the shared accelerometer and gyroscope data-ready signal to INT2.
    /// Call `stop` if setup fails after accessing the sensor.
    pub fn enable_sensor_reference(&mut self) -> Result<(), Error> {
        self.reference_enabled = true;
        let map = self.io.read_reg(0x58)? | 0xc0;
        self.write_reg(0x58, map)?;
        self.write_reg(0x54, 0x0a)?;
        if self.io.read_reg(0x58)? != map || self.io.read_reg(0x54)? != 0x0a {
            return Err(Error::InvalidData);
        }
        Ok(())
    }

    /// Enable die temperature reporting while preserving the sensor power modes.
    pub fn enable_temperature(&mut self) -> Result<(), Error> {
        let power = self.io.read_reg(0x7d)? | 0x08;
        self.write_reg(0x7d, power)?;
        if self.io.read_reg(0x7d)? != power {
            return Err(Error::InvalidData);
        }
        Ok(())
    }

    /// Read TEMPERATURE_0/1 together. The reset/unavailable code is not a temperature.
    pub fn temperature_c(&mut self) -> Result<f32, Error> {
        let mut bytes = [0; 2];
        self.io.read(0x22, &mut bytes)?;
        let raw = i16::from_le_bytes(bytes);
        if raw == i16::MIN {
            return Err(Error::InvalidData);
        }
        Ok(23.0 + f32::from(raw) / 512.0)
    }

    /// Stop sampling and disable the configured FIFO interrupt.
    pub fn stop(&mut self) -> Result<(), Error> {
        let reference = self.reference_enabled;
        let reference_stopped = if reference {
            self.write_reg(0x54, 0x02).and_then(|()| {
                if self.io.read_reg(0x54)? & 0x18 != 0 {
                    Err(Error::InvalidData)
                } else {
                    Ok(())
                }
            })
        } else {
            Ok(())
        };
        if reference_stopped.is_ok() {
            self.reference_enabled = false;
        }
        // These operations independently reduce the effects of an incomplete
        // shutdown. Attempt all of them even when a prior access failed.
        let mut result = reference_stopped;
        for (register, value) in [(0x58, 0), (0x53, 0x02), (0x7d, 0)] {
            result = result.and(self.write_reg(register, value));
        }
        for (register, mask, mismatch) in [
            (0x7d, 0x0f, Error::Bus),
            (0x58, 0xff, Error::InvalidData),
            (0x53, 0x18, Error::InvalidData),
        ] {
            let verified = self.io.read_reg(register).and_then(|value| {
                if value & mask == 0 {
                    Ok(())
                } else {
                    Err(mismatch)
                }
            });
            result = result.and(verified);
        }
        result
    }

    fn sensor_ticks(&mut self) -> Result<u32, Error> {
        let mut bytes = [0; 4];
        self.io.read(0x18, &mut bytes[..3])?;
        Ok(u32::from_le_bytes(bytes))
    }

    fn capture_time(
        &self,
        count: usize,
        observed_ticks: u32,
        period_ticks: u32,
        start_us: u64,
        end_us: u64,
    ) -> Option<(u32, u64)> {
        // At 25.6 kHz, 16 ticks equal 625 nominal microseconds.
        let age_ticks = observed_ticks % period_ticks + (count / 12 - 1) as u32 * period_ticks;
        let age_us = u64::from(age_ticks * 625 / 16);
        let sample_ticks = observed_ticks.wrapping_sub(age_ticks) & SENSOR_TIME_MASK;
        let earliest_us = start_us.saturating_sub(age_us);
        let latest_us = end_us.checked_sub(age_us)?;
        let capture_us = if let Some((last_ticks, last_us)) = self.last_sample {
            let earliest_us = earliest_us.max(last_us.saturating_add(1));
            let expected_ticks = (last_ticks + period_ticks) & SENSOR_TIME_MASK;
            if sample_ticks != expected_ticks || earliest_us > latest_us {
                return None;
            }
            let period_us = u64::from(period_ticks * 625 / 16);
            // Correct sensor drift only when the established phase lies outside
            // this observation's host-clock bracket.
            (last_us + period_us).clamp(earliest_us, latest_us)
        } else {
            earliest_us.midpoint(latest_us)
        };
        Some((sample_ticks, capture_us))
    }

    fn timed_length(
        &mut self,
        period_ticks: u32,
        now_us: &mut impl FnMut() -> u64,
    ) -> Result<Option<(usize, u32, u64)>, Error> {
        for _ in 0..3 {
            // Take the first clock, status and length from one register burst.
            // EVENT and INT_STATUS_0 are private to this driver and feature
            // interrupts are disabled. Reading the burst does not pop the FIFO.
            let mut snapshot = [0; 14];
            let start_us = now_us();
            self.io.read(0x18, &mut snapshot)?;
            let end_us = now_us();
            let before = u32::from_le_bytes([snapshot[0], snapshot[1], snapshot[2], 0]);
            let status = snapshot[5];
            if status & 1 != 0 {
                return Err(Error::Overflow);
            }
            if status & 4 != 0 {
                return Err(Error::Bus);
            }
            let count = usize::from(u16::from_le_bytes([snapshot[12], snapshot[13]]));
            // Headerless gyro XYZ and accel XYZ require 12 bytes per frame.
            if count > 2048 || count % 12 != 0 {
                return Err(Error::InvalidData);
            }
            // The count and clock must imply exactly the next unread slot.
            // A boundary crossed during the burst can change that inference.
            if self.last_sample.is_some() && count > 0 {
                if let Some((ticks, time)) =
                    self.capture_time(count, before, period_ticks, start_us, end_us)
                {
                    return Ok(Some((count, ticks, time)));
                }
            }

            // Establish the initial phase, or confirm an ambiguous burst,
            // with two observations from the same sensor sampling slot.
            let after = self.sensor_ticks()?;
            let after_us = now_us();
            if before / period_ticks != after / period_ticks {
                continue;
            }
            if count == 0 {
                return Ok(None);
            }
            let (ticks, time) = self
                .capture_time(count, after, period_ticks, end_us, after_us)
                .ok_or(Error::InvalidData)?;
            return Ok(Some((count, ticks, time)));
        }
        Err(Error::UnstableSnapshot)
    }

    /// Drain after an IRQ or ODR-derived wake. FIFO contents alone admit samples.
    pub fn drain(
        &mut self,
        mut now_us: impl FnMut() -> u64,
        mut emit: impl FnMut(Sample) -> bool,
    ) -> Result<Option<usize>, Error> {
        let period_ticks = SENSOR_TICKS_PER_SECOND * 1_000 / self.config.rate.milli_hz();
        let Some((count, mut sample_ticks, mut capture_us)) =
            self.timed_length(period_ticks, &mut now_us)?
        else {
            return Ok(Some(0));
        };
        let period_us = u64::from(period_ticks * 625 / 16);
        let mut remaining = count;
        let mut bytes = [0; 60];
        let [accel, gyro] = self.config.counts_scale();
        while remaining != 0 {
            let n = remaining.min(bytes.len());
            self.io.read(0x26, &mut bytes[..n])?;
            for frame in bytes[..n].as_chunks::<12>().0 {
                let axis = |i| f32::from(i16::from_le_bytes([frame[i], frame[i + 1]]));
                self.last_sample = Some((sample_ticks, capture_us));
                if !emit(Sample {
                    capture_us: Some(capture_us),
                    accel_mps2: [axis(6) * accel, axis(8) * accel, axis(10) * accel],
                    gyro_rps: [axis(0) * gyro, axis(2) * gyro, axis(4) * gyro],
                }) {
                    return Ok(None);
                }
                sample_ticks = (sample_ticks + period_ticks) & SENSOR_TIME_MASK;
                capture_us += period_us;
            }
            remaining -= n;
        }
        Ok(Some(count / 12))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use embedded_hal::i2c::{ErrorKind, ErrorType, Operation};
    use peripheral::imu::Imu as _;
    use std::vec::Vec;
    struct Delay {
        startup_waits: u8,
        write_waits: usize,
        last_wait_ns: u32,
    }
    impl Delay {
        fn new() -> Self {
            Self {
                startup_waits: 0,
                write_waits: 0,
                last_wait_ns: 0,
            }
        }
    }
    impl DelayNs for Delay {
        fn delay_ns(&mut self, ns: u32) {
            self.startup_waits += u8::from(ns == 1_000_000);
            self.write_waits += usize::from(ns == 2_000);
            self.last_wait_ns = ns;
        }
    }
    struct Bus {
        registers: [u8; 128],
        fifo: Vec<u8>,
        cursor: usize,
        fail_data: bool,
        fail_write: Option<(u8, u8)>,
        reject_write: Option<(u8, u8)>,
        mismatch_read: Option<(u8, u8)>,
        startup_reads: usize,
        writes: usize,
        ready_after: usize,
        clock_after_length: Option<u32>,
    }
    impl Bus {
        fn new() -> Self {
            let mut registers = [0; 128];
            registers[0] = 0x24;
            registers[0x21] = 1;
            registers[0x1a] = 0x10;
            Self {
                registers,
                fifo: Vec::new(),
                cursor: 0,
                fail_data: false,
                fail_write: None,
                reject_write: None,
                mismatch_read: None,
                startup_reads: 0,
                writes: 0,
                ready_after: 3,
                clock_after_length: None,
            }
        }

        fn set_sensor_ticks(&mut self, ticks: u32) {
            self.registers[0x18..=0x1a].copy_from_slice(&ticks.to_le_bytes()[..3]);
        }
    }
    impl ErrorType for Bus {
        type Error = ErrorKind;
    }
    impl I2c for Bus {
        fn transaction(
            &mut self,
            _: u8,
            operations: &mut [Operation<'_>],
        ) -> Result<(), Self::Error> {
            match operations {
                [Operation::Write(bytes)] => {
                    self.writes += 1;
                    if self.reject_write == Some((bytes[0], bytes[1])) {
                        return Err(ErrorKind::Other);
                    }
                    let reg = usize::from(bytes[0]);
                    if reg == 0x49 && bytes[1] & 0xc0 != 0 {
                        assert!(
                            self.startup_reads > self.ready_after,
                            "FIFO enabled before both sensors ready"
                        );
                    }
                    if reg != 0x5e {
                        self.registers[reg..reg + bytes.len() - 1].copy_from_slice(&bytes[1..]);
                    }
                    // A write can reach the sensor before the bus reports failure.
                    if self.fail_write == Some((bytes[0], bytes[1])) {
                        return Err(ErrorKind::Other);
                    }
                }
                [Operation::Write(reg), Operation::Read(bytes)] => match reg[0] {
                    0x03 => {
                        self.startup_reads += 1;
                        bytes[0] = if self.startup_reads > self.ready_after {
                            0xc0
                        } else {
                            0x80
                        };
                    }
                    0x18 if bytes.len() == 14 => {
                        bytes.copy_from_slice(&self.registers[0x18..0x26]);
                        bytes[12..].copy_from_slice(
                            &(self.fifo.len() as u16 - self.cursor as u16).to_le_bytes(),
                        );
                        if let Some(ticks) = self.clock_after_length.take() {
                            self.set_sensor_ticks(ticks);
                            self.fifo.extend_from_slice(&[0; 12]);
                        }
                    }
                    0x26 => {
                        if self.fail_data {
                            return Err(ErrorKind::Other);
                        }
                        assert!(bytes.len() <= 60 && bytes.len() % 12 == 0);
                        bytes.copy_from_slice(&self.fifo[self.cursor..self.cursor + bytes.len()]);
                        self.cursor += bytes.len();
                    }
                    _ => {
                        bytes.copy_from_slice(
                            &self.registers[usize::from(reg[0])..usize::from(reg[0]) + bytes.len()],
                        );
                        if let Some((mismatch_reg, mask)) = self.mismatch_read {
                            if reg[0] == mismatch_reg && !bytes.is_empty() {
                                bytes[0] ^= mask;
                            }
                        }
                    }
                },
                _ => return Err(ErrorKind::Other),
            }
            Ok(())
        }
    }
    #[test]
    fn initialization_requires_exact_status_and_configures_only_fifo_interrupts() {
        for status in [0, 2, 3, 5, 7, 8, 9, 0xff] {
            let mut bus = Bus::new();
            bus.registers[0x21] = status;
            assert!(matches!(
                Bmi270::<_, Delay>::open(bus, 0x68, Delay::new()),
                Err(Error::InvalidData)
            ));
        }
        let mut sensor = Bmi270::<_, Delay>::open(Bus::new(), 0x68, Delay::new()).unwrap();
        assert_eq!(sensor.delay.startup_waits, 3);
        // Reset, power-save exit and configuration activation have their own
        // longer waits. Every other write needs exactly one normal-mode gap.
        assert_eq!(sensor.delay.write_waits + 3, sensor.io.bus.writes);
        assert_eq!(sensor.io.bus.registers[0x40] & 0x0f, Odr::Odr100 as u8);
        assert_eq!(sensor.io.bus.registers[0x42] & 0x0f, Odr::Odr100 as u8);
        assert_eq!(
            sensor.io.bus.registers[0x41] & 0x03,
            AccRange::Range4g as u8
        );
        assert_eq!(sensor.io.bus.registers[0x43] & 0x0f, 0x08);
        assert_eq!(&sensor.io.bus.registers[0x46..0x48], &[12, 0]);
        assert_eq!(sensor.io.bus.registers[0x49], 0xc0);
        assert_eq!(sensor.io.bus.registers[0x58], 0x0b); // WM/full/error; no DRDY polling.
        sensor.stop().unwrap();
        assert_eq!(sensor.io.bus.registers[0x58], 0);
        assert_eq!(sensor.io.bus.registers[0x7d], 0);
    }

    #[test]
    fn die_temperature_preserves_power_and_decodes_signed_register_value() {
        let mut sensor = Bmi270::<_, Delay>::open(Bus::new(), 0x68, Delay::new()).unwrap();
        sensor.enable_temperature().unwrap();
        assert_eq!(sensor.io.bus.registers[0x7d], 0x0e);
        for (raw, expected) in [
            (0i16, 23.0),
            (512, 24.0),
            (-512, 22.0),
            (1, 23.0 + 1.0 / 512.0),
        ] {
            sensor.io.bus.registers[0x22..0x24].copy_from_slice(&raw.to_le_bytes());
            assert_eq!(sensor.temperature_c(), Ok(expected));
        }
        sensor.io.bus.registers[0x22..0x24].copy_from_slice(&i16::MIN.to_le_bytes());
        assert_eq!(sensor.temperature_c(), Err(Error::InvalidData));
        sensor.stop().unwrap();
        assert_eq!(sensor.io.bus.registers[0x7d], 0);
    }

    #[test]
    fn failed_writes_preserve_register_gaps_during_cleanup() {
        let mut sensor = Bmi270::<_, Delay>::open(Bus::new(), 0x68, Delay::new()).unwrap();
        sensor.io.bus.fail_write = Some((0x54, 0x0a));
        let before = sensor.delay.write_waits;
        assert_eq!(sensor.enable_sensor_reference(), Err(Error::Bus));
        assert_eq!(sensor.delay.write_waits - before, 2);

        sensor.io.bus.fail_write = Some((0x54, 0x02));
        let before = sensor.delay.write_waits;
        assert_eq!(sensor.stop(), Err(Error::Bus));
        assert_eq!(sensor.delay.write_waits - before, 4);
        assert_eq!(sensor.io.bus.registers[0x7d], 0);
    }

    #[test]
    fn failed_initialization_writes_preserve_longer_hardware_intervals() {
        for (register, value, wait_ns) in [
            (0x7e, 0xb6, 2_000_000),
            (0x7c, 0, 450_000),
            (0x59, 1, 20_000_000),
        ] {
            let mut bus = Bus::new();
            bus.fail_write = Some((register, value));
            let mut sensor = Device {
                io: I2cBus::new(bus, 0x68).unwrap(),
                delay: Delay::new(),
                config: Config::default(),
                reference_enabled: false,
                last_sample: None,
            };
            assert_eq!(sensor.initialize(), Err(Error::Bus));
            assert_eq!(sensor.delay.last_wait_ns, wait_ns);
        }
    }

    #[test]
    fn partial_sampling_start_attempts_shutdown_and_preserves_the_error() {
        let mut bus = Bus::new();
        bus.registers[0] = 0xff;
        assert_eq!(
            Bmi270::open(&mut bus, 0x68, Delay::new()).err(),
            Some(Error::InvalidData)
        );
        assert_eq!(bus.writes, 0, "an unidentified device must not be modified");

        for (failed_write, ready_after, mismatch, expected) in [
            (Some((0x7d, 0x06)), 3, None, Error::Bus),
            (None, 100, None, Error::Timeout),
            (Some((0x58, 0x0b)), 3, None, Error::Bus),
            (None, 3, Some((0x43, 1)), Error::InvalidData),
        ] {
            let mut bus = Bus::new();
            bus.fail_write = failed_write;
            bus.ready_after = ready_after;
            bus.mismatch_read = mismatch;
            assert_eq!(
                Bmi270::open(&mut bus, 0x68, Delay::new()).err(),
                Some(expected)
            );
            assert_eq!(bus.registers[0x58], 0);
            assert_eq!(bus.registers[0x53], 0x02);
            assert_eq!(bus.registers[0x7d], 0);
        }

        let mut bus = Bus::new();
        bus.mismatch_read = Some((0x43, 1));
        bus.reject_write = Some((0x7d, 0));
        assert_eq!(
            Bmi270::open(&mut bus, 0x68, Delay::new()).err(),
            Some(Error::InvalidData),
            "rollback failure must not replace the initiating error"
        );
        assert_eq!(bus.registers[0x58], 0);
        assert_eq!(bus.registers[0x53], 0x02);
        assert_eq!(bus.registers[0x7d], 0x06);
    }

    #[test]
    fn shutdown_attempts_each_independent_write_after_a_bus_failure() {
        let shutdown = [(0x54, 0x02), (0x58, 0), (0x53, 0x02), (0x7d, 0)];
        for failed in shutdown {
            let mut sensor = Bmi270::open(Bus::new(), 0x68, Delay::new()).unwrap();
            sensor.enable_temperature().unwrap();
            sensor.enable_sensor_reference().unwrap();
            sensor.io.bus.reject_write = Some(failed);
            let before = sensor.delay.write_waits;
            assert_eq!(sensor.stop(), Err(Error::Bus));
            assert_eq!(sensor.delay.write_waits - before, shutdown.len());
            for (register, stopped) in shutdown {
                assert_eq!(
                    sensor.io.bus.registers[register as usize] == stopped,
                    register != failed.0,
                    "register {register:#x}, failed write {failed:?}"
                );
            }
        }
    }

    #[test]
    fn shutdown_verifies_interrupt_disable_without_sensor_reference() {
        for (register, mask) in [(0x53, 0x08), (0x58, 0x01)] {
            let mut sensor = Bmi270::open(Bus::new(), 0x68, Delay::new()).unwrap();
            sensor.io.bus.mismatch_read = Some((register, mask));
            assert_eq!(sensor.stop(), Err(Error::InvalidData));
            assert_eq!(sensor.io.bus.registers[0x7d], 0);
        }
    }

    #[test]
    fn optional_shared_drdy_reference_uses_int2_and_cleans_up() {
        let mut sensor = Bmi270::<_, Delay>::open(Bus::new(), 0x68, Delay::new()).unwrap();
        assert_eq!(sensor.io.bus.registers[0x58], 0x0b);
        assert_eq!(sensor.io.bus.registers[0x54], 0);
        sensor.io.bus.registers[0x58] |= 0x80;
        sensor.enable_sensor_reference().unwrap();
        assert_eq!(sensor.io.bus.registers[0x58], 0xcb);
        assert_eq!(sensor.io.bus.registers[0x54], 0x0a);
        sensor.stop().unwrap();
        assert_eq!(sensor.io.bus.registers[0x58], 0);
        assert_eq!(sensor.io.bus.registers[0x54], 0x02);
    }

    #[test]
    fn optional_shared_drdy_reference_readback_failure_is_cleaned_by_stop() {
        let mut sensor = Bmi270::<_, Delay>::open(Bus::new(), 0x68, Delay::new()).unwrap();
        sensor.io.bus.mismatch_read = Some((0x58, 0x40));
        assert_eq!(sensor.enable_sensor_reference(), Err(Error::InvalidData));
        sensor.io.bus.mismatch_read = None;
        sensor.stop().unwrap();
        assert_eq!(sensor.io.bus.registers[0x58], 0);
        assert_eq!(sensor.io.bus.registers[0x54], 0x02);
    }

    #[test]
    fn configured_rate_and_ranges_are_read_back_and_used_for_conversion() {
        let (config, applied) = Bmi270::<Bus, Delay>::resolve(peripheral::imu::Config {
            min_rate_millihz: 30_000,
            max_rate_millihz: 60_000,
            accel_range_g: 8,
            gyro_range_dps: 125,
            max_delivery_interval_us: 20_000,
        })
        .unwrap();
        assert_eq!(applied.rate_millihz, 50_000);
        assert_eq!(
            Bmi270::<Bus, Delay>::BUFFERING,
            peripheral::imu::Buffering::Fifo
        );
        let mut sensor =
            Bmi270::<_, Delay>::open_configured(Bus::new(), 0x68, Delay::new(), config).unwrap();
        assert_eq!(sensor.io.bus.registers[0x40] & 0x0f, Odr::Odr50 as u8);
        assert_eq!(sensor.io.bus.registers[0x42] & 0x0f, Odr::Odr50 as u8);
        assert_eq!(
            sensor.io.bus.registers[0x41] & 0x03,
            AccRange::Range8g as u8
        );
        assert_eq!(sensor.io.bus.registers[0x43] & 0x0f, 0x0c);
        for axis in [0_i16, 0, 16384, 16384, 0, 0] {
            sensor.io.bus.fifo.extend_from_slice(&axis.to_le_bytes());
        }
        let mut sample = None;
        assert_eq!(
            sensor.read_available(|| 1_000_000, |value| {
                sample = Some(value);
                true
            }),
            Ok(Some(1))
        );
        let sample = sample.unwrap();
        assert!((sample.accel_mps2[0] - 4.0 * 9.80665).abs() < 1e-4);
        assert!((sample.gyro_rps[2] - 125.0 * core::f32::consts::PI / 180.0 / 2.0).abs() < 1e-5);
    }

    #[test]
    fn configured_initialization_rejects_readback_mismatch() {
        let mut bus = Bus::new();
        bus.mismatch_read = Some((0x43, 0x01));
        assert_eq!(
            Bmi270::<_, Delay>::open_configured(bus, 0x68, Delay::new(), Config::default(),).err(),
            Some(Error::InvalidData)
        );
    }
    #[test]
    fn fifo_requires_both_sensors_ready_and_initialization_has_a_deadline() {
        let mut bus = Bus::new();
        bus.ready_after = 100;
        assert!(matches!(
            Bmi270::<_, Delay>::open(bus, 0x68, Delay::new()),
            Err(Error::Timeout)
        ));
        let sensor = Bmi270::<_, Delay>::open(Bus::new(), 0x68, Delay::new()).unwrap();
        assert_eq!(sensor.io.bus.startup_reads, 4);
    }
    #[test]
    fn each_available_frame_is_delivered_without_waiting_for_a_batch() {
        let mut sensor = Bmi270::<_, Delay>::open(Bus::new(), 0x68, Delay::new()).unwrap();
        for frame in 1..=3 {
            sensor.io.bus.set_sensor_ticks(frame * 256);
            sensor.io.bus.fifo.extend_from_slice(&[0; 12]);
            let mut samples = Vec::new();
            assert_eq!(
                sensor.drain(|| 1_000_000 + u64::from(frame) * 10_000, |sample| {
                    samples.push(sample);
                    true
                }),
                Ok(Some(1))
            );
            assert_eq!(samples.len(), 1);
            assert_eq!(
                (samples[0].accel_mps2, samples[0].gyro_rps),
                ([0.0; 3], [0.0; 3])
            );
            assert_eq!(sensor.drain(|| 1_000_000, |_| panic!("duplicate sample")), Ok(Some(0)));
        }
    }
    #[test]
    fn fifo_bursts_preserve_all_samples_order_units_and_nominal_interval() {
        let mut sensor = Bmi270::<_, Delay>::open(Bus::new(), 0x68, Delay::new()).unwrap();
        for _ in 0..7 {
            for axis in [0_i16, 0, 16384, 8192, -8192, 0] {
                sensor.io.bus.fifo.extend_from_slice(&axis.to_le_bytes());
            }
        }
        let mut samples = Vec::new();
        assert_eq!(
            sensor.drain(|| 1_000_000, |sample| {
                samples.push(sample);
                true
            }),
            Ok(Some(7))
        );
        assert_eq!(samples.len(), 7);
        let times: Vec<_> = samples
            .iter()
            .map(|sample| sample.capture_us.unwrap())
            .collect();
        assert_eq!(
            times,
            [940_000, 950_000, 960_000, 970_000, 980_000, 990_000, 1_000_000],
        );
        for sample in &samples {
            assert!((sample.accel_mps2[0] - 9.80665).abs() < 1e-5);
            assert!((sample.accel_mps2[1] + 9.80665).abs() < 1e-5);
            assert!((sample.gyro_rps[2] - 17.453293).abs() < 1e-5);
        }
        assert_eq!(sensor.drain(|| 1_000_000, |_| panic!("replayed FIFO")), Ok(Some(0)));
    }
    #[test]
    fn fifo_snapshot_keeps_consecutive_slots_across_wrap_and_rejects_reuse() {
        let mut sensor = Bmi270::<_, Delay>::open(Bus::new(), 0x68, Delay::new()).unwrap();
        let mut times = Vec::new();
        let mut emit = |sample: Sample| {
            times.push(sample.capture_us.unwrap());
            true
        };
        sensor.io.bus.set_sensor_ticks(0xff_fe80);
        sensor.io.bus.fifo.extend_from_slice(&[0; 12]);
        assert_eq!(sensor.drain(|| 50_000, &mut emit), Ok(Some(1)));
        sensor.io.bus.set_sensor_ticks(0xff_ff80);
        sensor.io.bus.fifo.extend_from_slice(&[0; 12]);
        sensor.io.bus.clock_after_length = Some(0x10);
        let mut clock = [59_900, 60_100].into_iter();
        assert_eq!(sensor.drain(|| clock.next().unwrap(), &mut emit), Ok(Some(1)));
        let mut clock = [65_600, 65_680].into_iter();
        assert_eq!(sensor.drain(|| clock.next().unwrap(), &mut emit), Ok(Some(1)));
        sensor.io.bus.set_sensor_ticks(0x120);
        sensor.io.bus.fifo.extend_from_slice(&[0; 12]);
        let mut clock = [76_775, 76_825].into_iter();
        assert_eq!(sensor.drain(|| clock.next().unwrap(), &mut emit), Ok(Some(1)));
        assert_eq!(times, [45_000, 55_000, 65_000, 75_525]);
        sensor.io.bus.fifo.extend_from_slice(&[0; 12]);
        assert_eq!(
            sensor.drain(|| 1_000_000, |_| panic!("reused capture timestamp")),
            Err(Error::InvalidData)
        );
    }
    #[test]
    fn overflow_partial_frames_io_and_closed_consumers_are_explicit() {
        let mut sensor = Bmi270::<_, Delay>::open(Bus::new(), 0x68, Delay::new()).unwrap();
        sensor.io.bus.registers[0x1d] = 1;
        assert_eq!(
            sensor.read_available(|| 1_000_000, |_| true),
            Err(peripheral::imu::Error::Overflow)
        );
        sensor.io.bus.registers[0x1d] = 0;
        sensor.io.bus.fifo.push(0);
        assert_eq!(
            sensor.read_available(|| 1_000_000, |_| true),
            Err(peripheral::imu::Error::InvalidData)
        );
        sensor.io.bus.fifo.resize(24, 0);
        sensor.io.bus.fail_data = true;
        assert_eq!(
            sensor.read_available(|| 1_000_000, |_| true),
            Err(peripheral::imu::Error::Io)
        );
        sensor.io.bus.fail_data = false;
        assert_eq!(sensor.read_available(|| 1_000_000, |_| false), Ok(None));
    }
    include!("spi_tests.rs");
}
