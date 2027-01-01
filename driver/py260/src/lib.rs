// SPDX-License-Identifier: Apache-2.0
// Register command sequences derived from code copyright 2015-2021
// Espressif Systems (Shanghai) PTE LTD.
//! PY260 (MEGA CCM) camera module SCCB control.
//! Register protocol from Espressif esp32-camera v2.2.0 and M5Stack's
//! UnitCamS3-UserDemo (50410249). Both use Apache-2.0.
#![no_std]
#![deny(unsafe_code)]

use embedded_hal::i2c::I2c;

/// Fixed seven-bit SCCB device address.
pub const ADDRESS: u8 = 0x1f;
const SENSOR_ID: u16 = 0x039e;
const RESET: u16 = 0x0102;
const PIXEL_FORMAT: u16 = 0x0120;
const RESOLUTION: u16 = 0x0121;
const QUALITY: u16 = 0x012a;
const CLOCK_DIV: u16 = 0x0200;
const PLL_DIV: u16 = 0x0201;

/// Supported PY260 firmware revisions.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Revision {
    /// Camera reporting the older supported register protocol.
    Legacy,
    /// Camera reporting the current supported register protocol.
    Current,
}

/// Failure while probing or configuring the camera module.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Error<E> {
    /// The underlying bus operation failed.
    Bus(E),
    /// The caller's hardware wait operation failed.
    Wait(E),
    /// The camera revision or requested operation is unsupported.
    Unsupported,
    /// JPEG quality is outside the supported range.
    InvalidQuality,
}

/// Camera control driver retaining its bus and detected revision.
pub struct Py260<I> {
    bus: I,
    revision: Option<Revision>,
}

impl<I: I2c> Py260<I> {
    /// Create the driver for the fixed SCCB address without I/O.
    pub fn new(bus: I) -> Self {
        Self {
            bus,
            revision: None,
        }
    }

    fn read(&mut self, register: u16) -> Result<u8, Error<I::Error>> {
        let mut value = [0];
        self.bus
            .write_read(ADDRESS, &register.to_be_bytes(), &mut value)
            .map_err(Error::Bus)?;
        Ok(value[0])
    }

    fn read_legacy_id(&mut self) -> Result<u16, Error<I::Error>> {
        let mut high = [0];
        let mut low = [0];
        self.bus
            .write_read(ADDRESS, &[0], &mut high)
            .map_err(Error::Bus)?;
        self.bus
            .write_read(ADDRESS, &[1], &mut low)
            .map_err(Error::Bus)?;
        Ok(u16::from_be_bytes([high[0], low[0]]))
    }

    /// Read and validate the camera firmware identity and remember its revision.
    pub fn probe(&mut self) -> Result<Revision, Error<I::Error>> {
        let id = self
            .read(0)
            .and_then(|hi| self.read(1).map(|lo| u16::from_be_bytes([hi, lo])));
        // Older M5Stack modules use an eight-bit address for chip ID.
        if !matches!(id, Ok(SENSOR_ID)) && self.read_legacy_id()? != SENSOR_ID {
            return Err(Error::Unsupported);
        }
        match self.read(CLOCK_DIV)? {
            0xff => Ok(Revision::Legacy),
            0x01 | 0x02 => Ok(Revision::Current),
            _ => Err(Error::Unsupported),
        }
    }

    fn write(&mut self, register: u16, value: u8) -> Result<(), Error<I::Error>> {
        let [high, low] = register.to_be_bytes();
        self.bus
            .write(ADDRESS, &[high, low, value])
            .map_err(Error::Bus)
    }

    /// Initialize QVGA JPEG. Reset settling is a blocking task-context wait
    /// injected by the owner; no bus access occurs in a frame interrupt.
    pub fn configure_qvga(
        &mut self,
        revision: Revision,
        mut wait_ms: impl FnMut(u32) -> Result<(), I::Error>,
    ) -> Result<(), Error<I::Error>> {
        self.configure_qvga_inner(
            revision,
            |ms| wait_ms(ms).map_err(Error::Wait),
            |error| error,
        )
    }

    fn configure_qvga_inner<E>(
        &mut self,
        revision: Revision,
        mut wait_ms: impl FnMut(u32) -> Result<(), E>,
        mut map: impl FnMut(Error<I::Error>) -> E,
    ) -> Result<(), E> {
        self.write(RESET, 0).map_err(&mut map)?;
        if revision == Revision::Legacy {
            wait_ms(100)?;
        }
        self.write(RESET, 1).map_err(&mut map)?;
        wait_ms(1000)?;
        self.write(PIXEL_FORMAT, 1).map_err(&mut map)?;
        self.write(RESOLUTION, 1).map_err(&mut map)?;
        if revision == Revision::Current {
            self.write(CLOCK_DIV, 2).map_err(&mut map)?;
            self.write(PLL_DIV, 1).map_err(&mut map)?;
        }
        Ok(())
    }

    /// NuttX and other callers use 1..100, with higher values better.
    pub fn set_jpeg_quality(
        &mut self,
        revision: Revision,
        quality: u8,
    ) -> Result<(), Error<I::Error>> {
        if !(1..=100).contains(&quality) {
            return Err(Error::InvalidQuality);
        }
        let max = if revision == Revision::Legacy { 2 } else { 63 };
        let scale = ((100 - u16::from(quality)) * max + 49) / 99;
        self.write(QUALITY, scale as u8)
    }
}

impl<I: I2c> peripheral::camera::Sensor for Py260<I> {
    const NAME: &'static str = "PY260";
    const MODE: peripheral::camera::Mode = peripheral::camera::Mode {
        width: 320,
        height: 240,
        fps: 15,
        encoding: peripheral::camera::Encoding::Jpeg,
        jpeg_quality: Some(81),
    };

    fn probe(&mut self) -> Result<(), peripheral::camera::Error> {
        self.revision = None;
        self.revision = Some(Py260::probe(self).map_err(sensor_error)?);
        Ok(())
    }

    fn configure(
        &mut self,
        mut wait_ms: impl FnMut(u32) -> Result<(), peripheral::camera::Error>,
    ) -> Result<(), peripheral::camera::Error> {
        self.revision = None;
        let revision = Py260::probe(self).map_err(sensor_error)?;
        self.configure_qvga_inner(revision, &mut wait_ms, sensor_error)?;
        self.revision = Some(revision);
        Ok(())
    }

    fn startup_minimum_fps(&self) -> Option<u16> {
        // The current module can latch a half-rate pixel clock at startup
        // even when the commanded clock dividers read back correctly.
        (self.revision == Some(Revision::Current)).then_some(20)
    }

    fn set_jpeg_quality(&mut self, quality: u8) -> Result<(), peripheral::camera::Error> {
        let revision = self.revision.ok_or(peripheral::camera::Error::Io)?;
        Py260::set_jpeg_quality(self, revision, quality).map_err(sensor_error)
    }
}

fn sensor_error<E>(error: Error<E>) -> peripheral::camera::Error {
    match error {
        Error::Bus(_) | Error::Wait(_) => peripheral::camera::Error::Io,
        Error::Unsupported => peripheral::camera::Error::Unsupported,
        Error::InvalidQuality => peripheral::camera::Error::InvalidData,
    }
}
