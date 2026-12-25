//! Exclusive microphone capture as fixed-size blocks of mono PCM16.
#![deny(unsafe_code)]

use std::time::Instant;

/// Clock used by ordered block timestamps.
pub use acquisition::monotonic_us;

pub const SAMPLE_RATE_HZ: u32 = 16_000;
pub const SAMPLES_PER_BLOCK: usize = 320;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum DeviceError {
    Unsupported,
    Busy,
    Io,
    Timeout,
    InvalidData,
    Closed,
}

/// The permanent identity of the configured microphone. Names and aliases
/// share this object; obtaining a reference does not start capture.
pub trait Device: ownership::Sealed + Sync {
    fn id(&self) -> &'static str;

    /// Acquire capture through the same owner as [`open`] and [`stream`].
    /// Ownership lasts until all native buffers and callbacks have retired.
    fn open(&'static self) -> Result<impl Capture, DeviceError>;

    /// Start the existing latest-block worker with the acquisition worker budget.
    /// Acquisition happens in the worker. A competing owner or startup failure
    /// is reported by [`Stream::take`] or [`Stream::stop`].
    fn stream(&'static self) -> Result<impl Stream, DeviceError>;

    /// Start ordered PCM capture with a source-typed admission callback.
    /// The callback runs in the acquisition task; it admits a borrowed block
    /// into consumer-owned storage, without waiting for room or performing I/O.
    fn ordered<
        S: for<'a> FnMut(Event<'a>) -> messaging::DeliveryResult<Event<'a>> + Send + 'static,
    >(
        &'static self,
        sink: S,
    ) -> Result<impl OrderedStream, DeviceError>;
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Frame {
    /// Offset in samples from the beginning of this capture session.
    pub first_sample: u64,
    /// Monotonic observation time of the completion, including queue delay.
    pub observed_at: Instant,
}

pub trait Capture {
    /// Fill one complete block. Only a successful return provides valid samples.
    fn read(
        &mut self,
        until: Instant,
        samples: &mut [i16; SAMPLES_PER_BLOCK],
    ) -> Result<Frame, DeviceError>;

    /// Stop delivery and release the endpoint once buffers have retired.
    /// A timeout retains ownership. Call stop again to finish retirement.
    /// Native synchronous controls must themselves return for this deadline
    /// to be observed. Use `stream` to isolate them from the caller.
    fn stop(&mut self, until: Instant) -> Result<(), DeviceError>;
}

pub struct Block {
    pub frame: Frame,
    pub samples: [i16; SAMPLES_PER_BLOCK],
}

pub trait Stream {
    /// Take the latest complete block without waiting. Slow readers may skip
    /// blocks. Sample offsets identify gaps, and a terminal error is sticky.
    fn take(&mut self) -> Result<Option<Block>, DeviceError>;

    /// Cancel capture and wait at most 500 ms for the worker. A timeout
    /// retains the native owner; retry stop to observe completion.
    fn stop(&mut self) -> Result<(), DeviceError>;
}

/// One complete PCM block offered to an ordered consumer.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct OrderedBlock {
    /// Offset in samples from the beginning of this capture session.
    pub first_sample: u64,
    /// Completion observation on the shared monotonic acquisition clock.
    /// Includes native buffering, copy and requeue time.
    pub timestamp_us: u64,
    pub samples: [i16; SAMPLES_PER_BLOCK],
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum OrderedFault {
    /// No complete block was supplied by the source. The extent of loss is unknown.
    Capture {
        next_sample: u64,
        error: DeviceError,
    },
    /// The source did not produce the next contiguous block.
    Discontinuity { expected: u64, actual: u64 },
    /// The destination rejected this block. Nothing after it is admitted.
    Delivery {
        first_sample: u64,
        error: messaging::DeliveryError,
    },
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Event<'a> {
    /// Valid for this callback only. Copy into the destination's bounded
    /// storage if its admission succeeds.
    Block(&'a OrderedBlock),
    /// Best-effort notification. The fault also remains available from join().
    Failed(OrderedFault),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum OrderedError {
    Interrupted {
        fault: OrderedFault,
        retirement: Option<DeviceError>,
    },
    Retirement(DeviceError),
    /// The worker has not joined within the retirement wait budget.
    Pending,
    /// The worker terminated abnormally without a result.
    Worker,
}

/// Exclusive, loss-sensitive acquisition. Accepted blocks remain with the
/// consumer; rejection stops capture and keeps its first missing offset.
/// Dropping a session requests cancellation without joining.
pub trait OrderedStream {
    /// Request cancellation and wake the source. A complete in-flight read
    /// may still be offered; keep the endpoint live until joining.
    fn request_stop(&mut self);
    fn is_finished(&self) -> bool;

    /// After cancellation or terminal delivery, wait at most 500 ms. Pending
    /// keeps the worker and its owner live; retry join. Other outcomes are
    /// retained for subsequent calls.
    fn join(&mut self) -> Result<(), OrderedError>;

    fn stop(&mut self) -> Result<(), OrderedError> {
        self.request_stop();
        self.join()
    }
}

pub mod codec;

#[allow(dead_code, reason = "Unbound profiles do not acquire devices.")]
mod ownership;
pub use ownership::construction;
mod platform;
/// Default capture and streaming share ownership with named device access.
pub use platform::{open, ordered, stream, AVAILABLE};

#[cfg(any(test, platform = "nuttx"))]
mod session;
#[cfg(any(test, platform = "nuttx"))]
mod worker;

#[cfg(test)]
mod test_support;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn named_accessors_share_one_permanent_device() {
        let primary = construction::primary();
        assert_eq!(primary.id(), "audio");
        assert!(std::ptr::eq(primary, construction::devices::audio()));
        assert!(std::ptr::eq(
            primary,
            construction::devices::primary_audio()
        ));
    }

    #[cfg(not(platform = "nuttx"))]
    #[test]
    fn unconfigured_named_and_default_capture_are_unavailable() {
        assert!(matches!(open(), Err(DeviceError::Unsupported)));
        assert!(matches!(stream(), Err(DeviceError::Unsupported)));
        assert!(matches!(ordered(|_| Ok(())), Err(DeviceError::Unsupported)));
        assert!(matches!(
            construction::primary().open(),
            Err(DeviceError::Unsupported)
        ));
        assert!(matches!(
            construction::primary().stream(),
            Err(DeviceError::Unsupported)
        ));
        assert!(matches!(
            construction::primary().ordered(|_| Ok(())),
            Err(DeviceError::Unsupported)
        ));
    }
}
