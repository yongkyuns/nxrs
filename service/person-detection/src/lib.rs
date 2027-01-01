//! Run person detection on captured images and publish freshness-aware results.
//!
//! With the default `inference` feature, a session hands bounded copies of
//! input frames to a worker and applies a temporal presence policy. A busy
//! detector can decline new work. Consumers must treat expired or failed
//! results as [`Presence::Unavailable`]. The `wire` feature supplies a
//! versioned metadata contract for communication with a gateway or client.
#![cfg_attr(not(any(feature = "inference", feature = "wire")), no_std)]
#![forbid(unsafe_code)]

#[cfg(feature = "inference")]
mod inference;
#[cfg(feature = "inference")]
pub use inference::{
    Bounds, Detection, Detections, Error, Input, Observation, Policy, Score, Session, Snapshot,
    WorkerOptions, WorkerStats,
};

#[cfg(feature = "wire")]
pub mod wire;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[cfg_attr(
    feature = "wire",
    derive(serde::Serialize, serde::Deserialize),
    serde(rename_all = "lowercase")
)]
/// Freshness-aware person-presence state.
pub enum Presence {
    /// The source is stale, failed, or has no usable observation.
    #[default]
    Unavailable,
    /// Recent observations satisfy the clear-state policy.
    Clear,
    /// Recent observations satisfy the person-present policy.
    Person,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(
    feature = "wire",
    derive(serde::Serialize, serde::Deserialize),
    serde(rename_all = "snake_case")
)]
/// Reported state transition for presence events.
pub enum EventKind {
    /// Presence changed to person detected.
    PersonEntered,
    /// Presence changed to clear.
    PersonLeft,
    /// Presence evidence became unavailable.
    Unavailable,
}

/// Number of recent presence events retained per source session.
pub const EVENT_HISTORY: usize = 8;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(
    feature = "wire",
    derive(serde::Serialize, serde::Deserialize),
    serde(deny_unknown_fields)
)]
/// One presence transition with a sequence and source time.
pub struct Event {
    /// Monotonically increasing presence-event ID in the source session.
    pub id: u64,
    /// Event timestamp in source monotonic milliseconds.
    pub at_ms: u64,
    /// Type of presence transition.
    pub kind: EventKind,
}
