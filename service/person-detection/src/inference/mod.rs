//! Person-presence inference and temporal alert policy.

#[cfg(feature = "wire")]
mod publication;
#[cfg(not(feature = "wire"))]
mod publication {
    pub(super) struct Publication;

    impl Publication {
        pub(super) fn new() -> Result<Self, super::Error> {
            Ok(Self)
        }
        pub(super) fn update(&mut self, _: &super::Snapshot, _: bool, _: u64) {}
    }
}
#[cfg(test)]
mod policy_tests;
mod session;
mod worker;
#[cfg(test)]
mod worker_tests;

use crate::{EventKind, Presence};
pub use session::{Session, Snapshot};
pub use worker::{Input, WorkerOptions, WorkerStats};

/// Failures of person-inference configuration, frame submission or worker lifecycle.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    /// The detector or presence policy configuration is invalid.
    Configuration,
    /// The input image or frame metadata is invalid.
    Frame,
    /// Detector inference failed or is unavailable.
    Model,
    /// The caller's capture or owner clock violates ordering requirements.
    Clock,
    /// The inference worker failed or could not start.
    Worker,
    /// The inference session has stopped.
    Stopped,
}

pub use detector::{Bounds, Detection, Detections, Score};

impl From<detector::DeviceError> for Error {
    fn from(error: detector::DeviceError) -> Self {
        match error {
            detector::DeviceError::Configuration => Self::Configuration,
            detector::DeviceError::Frame => Self::Frame,
            detector::DeviceError::Model | detector::DeviceError::Unsupported => Self::Model,
        }
    }
}
/// Successful inference observation tied to its source frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Observation {
    /// Sequence of the original captured frame.
    pub sequence: u64,
    /// Capture epoch in monotonic milliseconds.
    pub captured_ms: u64,
    /// Measured inference duration in microseconds.
    pub inference_us: u64,
    /// Quantized image-level person confidence.
    pub score: Score,
    /// Bounded localized detections if the model supports them.
    pub objects: Detections,
}

/// Thresholds, confirmation count, and freshness limits for person presence.
#[derive(Clone, Copy, Debug)]
pub struct Policy {
    /// Person-entry confidence threshold in permille.
    pub enter_permille: u16,
    /// Person-exit confidence threshold in permille.
    pub leave_permille: u16,
    /// Minimum score of a localized box published by this service.
    pub minimum_box_permille: u16,
    /// Number of consecutive qualifying observations needed for a presence transition.
    pub confirmation_samples: u8,
    /// Maximum observation age in milliseconds.
    pub max_age_ms: u64,
    /// Maximum permitted gap between observations used for consecutive confirmation, in
    /// milliseconds.
    pub max_confirmation_gap_ms: u64,
}
impl Default for Policy {
    fn default() -> Self {
        Self {
            enter_permille: 500,
            leave_permille: 300,
            minimum_box_permille: 0,
            confirmation_samples: 2,
            max_age_ms: 5000,
            max_confirmation_gap_ms: 4000,
        }
    }
}

/// Hysteresis and consecutive fresh evidence prevent a single noisy inference
/// from toggling alarms. Expired/failed inference is unknown, never "clear".
struct Monitor {
    policy: Policy,
    localization: bool,
    presence: Presence,
    latest: Option<Observation>,
    candidate: Option<(Presence, u8)>,
    now_ms: u64,
    last_sequence: u64,
    last_capture_ms: u64,
}
impl Monitor {
    pub fn new(policy: Policy) -> Result<Self, Error> {
        if policy.enter_permille > 1000
            || policy.minimum_box_permille > 1000
            || policy.leave_permille >= policy.enter_permille
            || policy.confirmation_samples == 0
            || policy.max_age_ms == 0
            || policy.max_confirmation_gap_ms == 0
        {
            return Err(Error::Configuration);
        }
        Ok(Self {
            policy,
            localization: false,
            presence: Presence::Unavailable,
            latest: None,
            candidate: None,
            now_ms: 0,
            last_sequence: 0,
            last_capture_ms: 0,
        })
    }
    /// Localized models report accepted boxes separately from their raw peak
    /// score. Empty accepted output is fresh negative evidence even when a
    /// rejected candidate's score sits inside the presence-only hysteresis band.
    #[cfg(test)]
    fn with_capabilities(
        policy: Policy,
        capabilities: detector::Capabilities,
    ) -> Result<Self, Error> {
        let mut monitor = Self::new(policy)?;
        monitor.localization = capabilities.localization;
        Ok(monitor)
    }
    pub fn presence(&self) -> Presence {
        self.presence
    }
    pub fn latest(&self) -> Option<Observation> {
        self.latest
    }
    fn clock(&mut self, now_ms: u64) -> Result<(), Error> {
        if now_ms < self.now_ms {
            return Err(Error::Clock);
        }
        self.now_ms = now_ms;
        Ok(())
    }
    pub fn tick(&mut self, now_ms: u64) -> Result<Option<EventKind>, Error> {
        self.clock(now_ms)?;
        if self
            .latest
            .is_some_and(|v| now_ms.saturating_sub(v.captured_ms) > self.policy.max_age_ms)
        {
            return Ok(self.unavailable());
        }
        Ok(None)
    }
    pub fn unavailable(&mut self) -> Option<EventKind> {
        self.candidate = None;
        self.latest = None;
        if self.presence == Presence::Unavailable {
            return None;
        }
        self.presence = Presence::Unavailable;
        Some(EventKind::Unavailable)
    }
    pub fn observe(
        &mut self,
        mut observation: Observation,
        now_ms: u64,
    ) -> Result<Option<EventKind>, Error> {
        self.clock(now_ms)?;
        if observation.sequence <= self.last_sequence
            || observation.captured_ms > now_ms
            || observation.captured_ms < self.last_capture_ms
        {
            return Err(Error::Frame);
        }
        self.last_sequence = observation.sequence;
        self.last_capture_ms = observation.captured_ms;
        if now_ms - observation.captured_ms > self.policy.max_age_ms {
            return Ok(self.unavailable());
        }
        if self.latest.is_some_and(|v| {
            observation.captured_ms - v.captured_ms > self.policy.max_confirmation_gap_ms
        }) {
            self.candidate = None;
        }
        if self.localization {
            for detection in &mut observation.objects.boxes {
                if detection.is_some_and(|d| d.score.permille() < self.policy.minimum_box_permille) {
                    *detection = None;
                }
            }
        }
        self.latest = Some(observation);
        let desired = if self.localization {
            if observation.objects.is_empty() {
                Presence::Clear
            } else {
                Presence::Person
            }
        } else if observation.score.permille() >= self.policy.enter_permille {
            Presence::Person
        } else if observation.score.permille() <= self.policy.leave_permille {
            Presence::Clear
        } else {
            self.candidate = None;
            return Ok(None);
        };
        if desired == self.presence {
            self.candidate = None;
            return Ok(None);
        }
        let count = match self.candidate {
            Some((state, count)) if state == desired => count.saturating_add(1),
            _ => 1,
        };
        self.candidate = Some((desired, count));
        if count < self.policy.confirmation_samples {
            return Ok(None);
        }
        let previous = self.presence;
        self.presence = desired;
        self.candidate = None;
        Ok(match desired {
            Presence::Person => Some(EventKind::PersonEntered),
            Presence::Clear if previous == Presence::Person => Some(EventKind::PersonLeft),
            _ => None,
        })
    }
}
