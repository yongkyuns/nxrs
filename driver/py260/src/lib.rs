// SPDX-License-Identifier: Apache-2.0
// Register command sequences derived from code copyright 2015-2021
// Espressif Systems (Shanghai) PTE LTD.
//! PY260 (MEGA CCM) camera module SCCB control.
//! Register protocol from Espressif esp32-camera v2.2.0 and M5Stack's
//! UnitCamS3-UserDemo (50410249). Both use Apache-2.0.
#![no_std]
#![deny(unsafe_code)]

use embedded_hal::i2c::I2c;

pub const ADDRESS: u8 = 0x1f;
const SENSOR_ID: u16 = 0x039e;
const RESET: u16 = 0x0102;
const PIXEL_FORMAT: u16 = 0x0120;
const RESOLUTION: u16 = 0x0121;
const QUALITY: u16 = 0x012a;
const CLOCK_DIV: u16 = 0x0200;
const PLL_DIV: u16 = 0x0201;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Revision {
    Legacy,
    Current,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Error<E> {
    Bus(E),
    Wait(E),
    Unsupported,
    InvalidQuality,
}

pub struct Py260<I> {
    bus: I,
}

impl<I: I2c> Py260<I> {
    pub fn new(bus: I) -> Self {
        Self { bus }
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
        self.write(RESET, 0)?;
        if revision == Revision::Legacy {
            wait_ms(100).map_err(Error::Wait)?;
        }
        self.write(RESET, 1)?;
        wait_ms(1000).map_err(Error::Wait)?;
        self.write(PIXEL_FORMAT, 1)?;
        self.write(RESOLUTION, 1)?;
        if revision == Revision::Current {
            self.write(CLOCK_DIV, 2)?;
            self.write(PLL_DIV, 1)?;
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

#[cfg(target_os = "nuttx")]
mod platform;
#[cfg(any(test, target_os = "nuttx"))]
mod session;
