//! One native sensor-control adapter; the video driver owns frame DMA.
use core::ffi::c_void;
use core::sync::atomic::{AtomicU8, Ordering};
use peripheral::camera::{Encoding, Error, Sensor};
use std::sync::Mutex;

pub(super) mod session;
use super::ffi::sensor as ffi;
use session::{Admission, Session};

pub(super) const OK: i32 = 0;
const INVALID: i32 = 1;
const UNAVAILABLE: i32 = 2;
const BUSY: i32 = 3;
const CLOSED: i32 = 4;

fn error(error: Error) -> i32 {
    match error {
        Error::Unsupported => UNAVAILABLE,
        Error::InvalidData => INVALID,
        Error::Io => 5,
    }
}

pub(super) fn admission(error: Admission) -> i32 {
    match error {
        Admission::Closed => CLOSED,
        Admission::Busy => BUSY,
    }
}

/// Permanent storage constructed by the selected device catalogue.
pub struct Slot<S> {
    device: Mutex<Option<S>>,
    pub(super) quality: AtomicU8,
    pub(super) session: Session,
}

impl<S: Sensor + Send + 'static> Slot<S> {
    pub const MODE: peripheral::camera::Mode = S::MODE;
    pub const fn new() -> Self {
        Self {
            device: Mutex::new(None),
            quality: AtomicU8::new(match S::MODE.jpeg_quality {
                Some(value) => value,
                None => 0,
            }),
            session: Session::new(),
        }
    }

    /// Board registration is single-owner and precedes video registration.
    ///
    /// # Safety
    /// The BSP must serialize all native sensor registration and rollback,
    /// and must not register another slot while this endpoint exists.
    #[allow(unsafe_code)]
    pub unsafe fn bind(&'static self, sensor: S) -> *mut c_void {
        if S::MODE
            .jpeg_quality
            .is_some_and(|quality| !(1..=100).contains(&quality))
        {
            return core::ptr::null_mut();
        }
        let Ok(mut device) = self.device.try_lock() else {
            return core::ptr::null_mut();
        };
        if device.is_some() {
            return core::ptr::null_mut();
        }
        *device = Some(sensor);
        let encoding = match S::MODE.encoding {
            Encoding::Jpeg => 0,
            Encoding::Rgb565 => 1,
            Encoding::Yuyv => 2,
        };
        let result = ffi::bind(self, S::NAME, S::MODE, encoding, &Self::METHODS);
        if result.is_null() {
            *device = None;
        }
        result
    }

    /// Only board registration rollback may forget a sensor. The native
    /// capture endpoint never acquired ownership on that path.
    ///
    /// # Safety
    /// Only the bound slot may be forgotten, after native registration failed
    /// and no video callback can be admitted or running.
    #[allow(unsafe_code)]
    pub unsafe fn forget(&'static self) -> bool {
        let Ok(mut device) = self.device.try_lock() else {
            return false;
        };
        if device.is_none() {
            return false;
        }
        self.session.close();
        ffi::forget();
        *device = None;
        true
    }

    fn with(&self, operation: impl FnOnce(&mut S) -> Result<(), Error>) -> i32 {
        let Ok(mut sensor) = self.device.try_lock() else {
            return BUSY;
        };
        let Some(sensor) = sensor.as_mut() else {
            return CLOSED;
        };
        operation(sensor).map_or_else(error, |_| OK)
    }

    pub(super) fn probe(&self) -> i32 {
        if let Err(error) = self.session.init() {
            return admission(error);
        }
        let result = self.with(S::probe);
        self.session.finish(false);
        result
    }

    pub(super) fn init(&self) -> i32 {
        if let Err(error) = self.session.init() {
            return admission(error);
        }
        super::SENSOR_STARTUP_MIN_FPS.store(0, Ordering::Release);
        let result = self.with(|sensor| {
            sensor.configure(ffi::wait)?;
            if S::MODE.jpeg_quality.is_some() {
                sensor.set_jpeg_quality(self.quality.load(Ordering::Acquire))?;
            }
            super::SENSOR_STARTUP_MIN_FPS.store(
                u32::from(sensor.startup_minimum_fps().unwrap_or(0)),
                Ordering::Release,
            );
            Ok(())
        });
        self.session.finish(result == OK);
        result
    }

    pub(super) fn set_quality(&self, quality: u8) -> i32 {
        if !(1..=100).contains(&quality) {
            return INVALID;
        }
        if S::MODE.jpeg_quality.is_none() {
            return UNAVAILABLE;
        }
        if let Err(error) = self.session.control() {
            return admission(error);
        }
        let result = self.with(|sensor| sensor.set_jpeg_quality(quality));
        if result == OK {
            self.quality.store(quality, Ordering::Release);
        }
        self.session.finish(true);
        result
    }
}
