//! Read-only recorded sensor input, paced on one shared capture clock.
//!
//! Each existing HAL worker decodes one record at a time. This helper has no
//! thread, input queue, file I/O or allocation proportional to the recording.

mod records;
pub use records::{GnssRecord, Header, ImuRecord};
#[cfg(test)]
mod tests;

use crate::Wake;
use std::{
    io,
    sync::{
        atomic::{AtomicBool, Ordering},
        Condvar, Mutex,
    },
    time::{Duration, Instant},
};

const GNSS_BIT: u8 = 4;

/// Failures of recorded sensor replay validation or acquisition.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    /// The recording or requested source is invalid.
    InvalidData,
    /// The replay source is already exclusively leased.
    Busy,
    /// The replay operation was cancelled or interrupted.
    Interrupted,
}

/// One recording and start barrier for one or two IMUs and one GNSS device.
/// Both IMUs intentionally replay the same measured stream for load testing.
/// All configured devices must open before the capture clock starts.
pub struct Recording {
    bytes: &'static [u8],
    imu_count: usize,
    state: Mutex<State>,
    changed: Condvar,
}

struct State {
    generation: u64,
    active: u8,
    ready: u8,
    finished: u8,
    termination: Option<Termination>,
    epoch: Option<Epoch>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Termination {
    Cancelled,
    Interrupted,
}

#[derive(Clone, Copy)]
struct Epoch {
    instant: Instant,
    capture_us: u64,
}

impl Recording {
    /// Create a static recording wrapper over prepared bytes and the declared IMU source count.
    pub const fn new(bytes: &'static [u8], imu_count: usize) -> Self {
        Self {
            bytes,
            imu_count,
            state: Mutex::new(State {
                generation: 0,
                active: 0,
                ready: 0,
                finished: 0,
                termination: None,
                epoch: None,
            }),
            changed: Condvar::new(),
        }
    }

    /// Acquire exclusive replay access for the specified IMU lane.
    pub fn lease_imu(&'static self, index: usize) -> Result<Lease, Error> {
        if index >= self.imu_count || index >= 2 {
            return Err(Error::InvalidData);
        }
        self.lease(1 << index)
    }

    /// Acquire exclusive replay access for the GNSS source.
    pub fn lease_gnss(&'static self) -> Result<Lease, Error> {
        self.lease(GNSS_BIT)
    }

    fn lease(&'static self, bit: u8) -> Result<Lease, Error> {
        self.header()?;
        let mut state = self.state.lock().map_err(|_| Error::Interrupted)?;
        if state.active == 0 {
            state.generation = state.generation.checked_add(1).ok_or(Error::Interrupted)?;
            state.ready = 0;
            state.finished = 0;
            state.termination = None;
            state.epoch = None;
        }
        if state.active & bit != 0 || state.termination.is_some() || state.epoch.is_some() {
            return Err(Error::Busy);
        }
        state.active |= bit;
        Ok(Lease {
            endpoint: Endpoint {
                recording: self,
                bit,
                generation: state.generation,
            },
        })
    }
}

/// Keep the lease with the HAL sink until its acquisition worker has joined.
pub struct Lease {
    endpoint: Endpoint,
}
impl Lease {
    /// Return the endpoint associated with this active replay lease.
    pub fn endpoint(&self) -> Endpoint {
        self.endpoint
    }
}
impl Drop for Lease {
    fn drop(&mut self) {
        let recording = self.endpoint.recording;
        if let Ok(mut state) = recording.state.lock() {
            if state.generation == self.endpoint.generation {
                if state.finished & self.endpoint.bit == 0 && state.termination.is_none() {
                    state.termination = Some(Termination::Interrupted);
                }
                state.active &= !self.endpoint.bit;
                recording.changed.notify_all();
            }
        }
    }
}

/// Replay endpoint sharing the recording schedule and cancellation state.
#[derive(Clone, Copy)]
pub struct Endpoint {
    recording: &'static Recording,
    bit: u8,
    generation: u64,
}

impl Endpoint {
    /// Wait for the original sample deadline after every worker is ready.
    /// A late worker retains capture time; playback does not stretch the clock.
    pub fn wait(&self, offset_us: u32, stop: &AtomicBool) -> Result<Option<u64>, Error> {
        let recording = self.recording;
        let mut state = recording.state.lock().map_err(|_| Error::Interrupted)?;
        loop {
            if state.generation != self.generation || state.active & self.bit == 0 {
                return Err(Error::Interrupted);
            }
            if stop.load(Ordering::Acquire) {
                // The worker can observe its stop flag before the owner wakes it.
                self.terminate(&mut state, Termination::Cancelled);
                return Ok(None);
            }
            match state.termination {
                Some(Termination::Cancelled) => return Ok(None),
                Some(Termination::Interrupted) => return Err(Error::Interrupted),
                None => {}
            }
            state.ready |= self.bit;
            let expected = ((1 << recording.imu_count) - 1) | GNSS_BIT;
            if state.epoch.is_none() && state.ready == expected {
                // Sample this pair once for all streams on the device clock.
                let capture_us = crate::monotonic_us();
                state.epoch = Some(Epoch {
                    instant: Instant::now(),
                    capture_us,
                });
                recording.changed.notify_all();
            }
            if let Some(epoch) = state.epoch {
                let deadline = epoch
                    .instant
                    .checked_add(Duration::from_micros(u64::from(offset_us)))
                    .ok_or(Error::InvalidData)?;
                let remaining = deadline.saturating_duration_since(Instant::now());
                if remaining.is_zero() {
                    return epoch
                        .capture_us
                        .checked_add(u64::from(offset_us))
                        .map(Some)
                        .ok_or(Error::InvalidData);
                }
                (state, _) = recording
                    .changed
                    .wait_timeout(state, remaining)
                    .map_err(|_| Error::Interrupted)?;
            } else {
                state = recording
                    .changed
                    .wait(state)
                    .map_err(|_| Error::Interrupted)?;
            }
        }
    }

    /// Both streams end together, including a final GNSS outage.
    pub fn finish(&self, stop: &AtomicBool) -> Result<(), Error> {
        if self
            .wait(self.recording.header()?.duration_us, stop)?
            .is_some()
        {
            let mut state = self
                .recording
                .state
                .lock()
                .map_err(|_| Error::Interrupted)?;
            if state.generation != self.generation
                || state.termination == Some(Termination::Interrupted)
            {
                return Err(Error::Interrupted);
            }
            state.finished |= self.bit;
        }
        Ok(())
    }

    /// Retire a bad stream before its terminal event is delivered. Its peers
    /// must see an interruption even if delivery waits for sink capacity.
    pub fn fail(&self) {
        let _ = self.terminate_current(Termination::Interrupted);
    }

    fn terminate(&self, state: &mut State, termination: Termination) {
        if state.termination.is_none() {
            state.termination = Some(termination);
            self.recording.changed.notify_all();
        }
    }

    fn terminate_current(&self, termination: Termination) -> io::Result<()> {
        // Share wait()'s lock so termination cannot race past its notification.
        let mut state = self
            .recording
            .state
            .lock()
            .map_err(|_| io::ErrorKind::Other)?;
        if state.generation == self.generation && state.active & self.bit != 0 {
            self.terminate(&mut state, termination);
        }
        Ok(())
    }
}

impl Wake for Endpoint {
    fn wake(&self) -> io::Result<()> {
        self.terminate_current(Termination::Cancelled)
    }
}
