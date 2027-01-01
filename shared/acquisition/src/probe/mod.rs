//! Optional task-context acquisition timing and bus transaction observers.
//! Observers must not block; the caller owns acquisition and cleanup policy.
use std::time::Instant;

#[cfg(not(feature = "probe"))]
mod disabled;
#[cfg(feature = "probe")]
mod enabled;

// Select the recorder once. Host observers remain usable without native notes.
#[cfg(all(feature = "probe", target_os = "nuttx"))]
#[path = "../platform/nuttx/ffi/trace.rs"]
#[allow(unsafe_code)]
mod recorder;
#[cfg(all(feature = "probe", not(target_os = "nuttx")))]
mod recorder {
    pub fn record(_: u8, _: &[u8]) {}
}

#[cfg(not(feature = "probe"))]
pub use disabled::{Observed, Trace};
#[cfg(feature = "probe")]
pub use enabled::{Observed, Trace};

/// Typed task-context timing observation from acquisition instrumentation.
#[derive(Clone, Copy, Debug)]
pub enum Timing {
    /// The caller finished waiting for readiness and acknowledging its source.
    Wake {
        /// Monotonic instant at which readiness was observed.
        at: Instant,
        /// Scheduled timer deadline for periodic readiness, when applicable.
        periodic_deadline: Option<Instant>,
    },
    /// Synchronous I²C/SPI transaction interval, including adapter and kernel wait.
    Ioctl {
        /// Monotonic start of the native ioctl.
        start: Instant,
        /// Monotonic completion of the native ioctl.
        end: Instant,
    },
    /// A batch drain returned, including decoding and delivery. Failure or early
    /// termination sets `complete` to false.
    Drain {
        /// Monotonic completion of the drain observation.
        at: Instant,
        /// Whether the drain completed.
        complete: bool,
    },
}
