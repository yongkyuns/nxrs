//! Live wellness observations over caller-selected HAL devices.
//!
//! Processing executes on the existing IMU/PPG acquisition owners and the
//! caller's temperature deadline. No service thread or raw-sample queue.
mod activity;
mod optical;
mod thermal;

use crate::MotionWindow;
use activity::{Activity, RETIRE_RETRY};
use std::time::Instant;

/// Latest independently fresh observations. Missing or invalid fields are absent.
pub struct Readings {
    /// Latest observed step count, when available.
    pub steps: Option<u32>,
    /// Latest available pulse estimate in beats per minute.
    pub pulse_bpm: Option<u16>,
    /// Latest available local temperature in degrees Celsius.
    pub skin_temperature_c: Option<f32>,
    /// Next sensor progress deadline for the owning task.
    pub next_deadline: Option<Instant>,
}

/// A failed optical open or terminal acquisition result.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OpticalFault {
    /// Opening the optical sensor failed.
    Open(ppg::DeviceError),
    /// Optical capture or retirement ended with a retained fault.
    Capture(ppg::Fault),
}

/// Retained device faults. An optional unbound source is absent without a fault.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Faults {
    /// Retained motion acquisition fault, if any.
    pub imu: Option<imu::DeviceError>,
    /// Optical initialization or capture fault, if any.
    pub optical: Option<OpticalFault>,
    /// Temperature acquisition fault, if any.
    pub temperature: Option<temperature::DeviceError>,
    /// Temperature retirement fault, if any.
    pub temperature_retirement: Option<temperature::DeviceError>,
}

/// The caller retains its owner and wait point until all sensors retire.
pub enum Retirement {
    /// Retirement is waiting until the supplied monotonic instant.
    Pending(Instant),
    /// Retirement completed and returned the retained sensor faults.
    Complete(Faults),
}

/// Owns the configured sensor lifetimes and supplies timestamped wellness inputs to the caller.
pub struct Sources<P, T> {
    activity: Activity,
    optical: optical::Optical<P>,
    thermal: thermal::Thermal<T>,
    imu_error: Option<imu::DeviceError>,
    retiring: bool,
}

/// Supply the selected devices and one bounded task-context notification.
/// The service owns health cadence and motion/pulse qualification; the HALs
/// own physical acquisition and conversion readiness.
pub fn start(
    imu: &'static impl imu::Device,
    ppg: &'static impl ppg::Device,
    temperature: &'static impl temperature::Device,
    wake: impl FnMut() + Clone + Send + 'static,
) -> Sources<impl ppg::Session, impl temperature::Session> {
    let (motion, [motion_reader]) = messaging::latest::channel(MotionWindow::default());
    let optical = optical::start(ppg, motion_reader, wake.clone());
    let activity = Activity::start(imu, (!optical.is_quiescent()).then_some(motion), wake);
    let thermal = thermal::start(temperature);
    let imu_error = activity.initial_fault();
    Sources {
        activity,
        optical,
        thermal,
        imu_error,
        retiring: false,
    }
}

impl<P: ppg::Session, T: temperature::Session> Sources<P, T> {
    /// Advance cooperative temperature work and read fresh health observations.
    /// Use the returned deadline with the consumer's existing wait point.
    pub fn reading(&mut self, now: Instant) -> Readings {
        if self.retiring {
            return Readings {
                steps: None,
                pulse_bpm: None,
                skin_temperature_c: None,
                next_deadline: None,
            };
        }
        let (activity, activity_deadline) = self.activity.reading(now);
        if let Some(error) = activity.fault() {
            self.imu_error.get_or_insert(error);
        }
        let (pulse, pulse_deadline) = self.optical.reading(now);
        let (skin_temperature_c, temperature_deadline) = self.thermal.reading(now);
        let pulse_bpm = pulse.and_then(|(bpm, segment)| {
            (activity.stationary_segment(now) == Some(segment)).then_some(bpm)
        });
        Readings {
            steps: activity.steps(now),
            pulse_bpm,
            skin_temperature_c,
            next_deadline: activity_deadline
                .into_iter()
                .chain(pulse_deadline)
                .chain(temperature_deadline)
                .min(),
        }
    }

    /// Faults remain observable even when a source has already retired.
    pub fn faults(&self) -> Faults {
        Faults {
            imu: self.imu_error,
            optical: self.optical.fault,
            temperature: self.thermal.fault,
            temperature_retirement: self.thermal.retirement_fault,
        }
    }

    /// Request cancellation and advance joined retirement without another worker.
    /// Retry at the reported deadline until the native owners are quiescent.
    pub fn retire(&mut self) -> Retirement {
        self.retiring = true;
        if let Err(error) = self.activity.stop() {
            self.imu_error.get_or_insert(error);
        }
        let _ = self.optical.stop();
        let thermal_deadline = self.thermal.stop();
        let sensors_active = !self.activity.is_quiescent() || !self.optical.is_quiescent();
        let next = thermal_deadline
            .into_iter()
            .chain(sensors_active.then(|| Instant::now() + RETIRE_RETRY))
            .min();
        match next {
            Some(deadline) => Retirement::Pending(deadline),
            None => Retirement::Complete(self.faults()),
        }
    }
}
