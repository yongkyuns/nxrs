//! Timestamped latest values with a retained terminal failure.
use crate::latest;
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc,
};
use std::time::{Duration, Instant};

/// Latest-value observation with explicit freshness or source state.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Reading<T> {
    /// Awaiting the first usable observation.
    Waiting,
    /// A current value within its freshness interval.
    Live(T),
    /// The latest observation is stale or continuity was invalidated.
    Stale,
    /// The source retained a terminal fault.
    Fault,
}

/// One delivered source event with its receipt timestamp.
#[derive(Clone, Copy)]
pub struct Received<T> {
    /// Owned event payload.
    pub value: T,
    /// Monotonic time the receiving owner observed the event.
    pub at: Instant,
}

/// One source lifetime. Startup and joined teardown can mark the same state as
/// its exclusive publisher without competing for the latest-value writer.
#[derive(Default)]
struct Flags {
    failed: AtomicBool,
    stale: AtomicBool,
}
/// Shared freshness and terminal-failure state for a publication.
#[derive(Clone, Default)]
pub struct SourceState(Arc<Flags>);
impl SourceState {
    /// Retain a source failure and report whether the state changed.
    pub fn fail(&self) -> bool {
        !self.0.failed.swap(true, Ordering::AcqRel)
    }
    /// Whether a terminal source failure has been recorded.
    pub fn failed(&self) -> bool {
        self.0.failed.load(Ordering::Acquire)
    }
    /// An explicit stale indication, independently of the last receipt time.
    pub fn set_stale(&self, stale: bool) {
        self.0.stale.store(stale, Ordering::Release);
    }
    /// Whether the source's current publication is marked stale.
    pub fn stale(&self) -> bool {
        self.0.stale.load(Ordering::Acquire)
    }
}

/// Single publisher for a fixed set of independent latest-value readers.
pub struct Publisher<T: Copy + Send, const READERS: usize> {
    values: latest::Publisher<Option<Received<T>>, READERS>,
    fault: SourceState,
}

impl<T: Copy + Send, const READERS: usize> Publisher<T, READERS> {
    /// Clone a handle to the shared publication state.
    pub fn state(&self) -> SourceState {
        self.fault.clone()
    }
    /// Retain a terminal source failure.
    pub fn fail(&self) -> bool {
        self.fault.fail()
    }
    /// Publish a new value with its monotonic receipt time.
    pub fn publish(&mut self, value: T, at: Instant) {
        if !self.fault.failed() {
            self.values.publish(Some(Received { value, at }));
        }
    }
}

/// Independent latest-value reader applying its own freshness checks.
pub struct Reader<T: Copy + Send> {
    values: latest::Reader<Option<Received<T>>>,
    fault: SourceState,
}

impl<T: Copy + Send> Reader<T> {
    /// Read the current value and evaluate freshness against the supplied time and maximum age.
    pub fn read(&mut self, now: Instant, fresh_for: Duration) -> Reading<T> {
        self.read_with(now, |_| fresh_for)
    }
    /// Read the current value with an age limit computed from that value.
    pub fn read_with(&mut self, now: Instant, freshness: impl FnOnce(T) -> Duration) -> Reading<T> {
        let value = self.values.read();
        if self.fault.failed() {
            return Reading::Fault;
        }
        match value {
            None => Reading::Waiting,
            Some(sample) if now.saturating_duration_since(sample.at) < freshness(sample.value) => {
                Reading::Live(sample.value)
            }
            Some(_) => Reading::Stale,
        }
    }
}

/// Construct a single publisher and fixed number of independent readers.
pub fn publication<T: Copy + Send, const READERS: usize>(
    fault: SourceState,
) -> (Publisher<T, READERS>, [Reader<T>; READERS]) {
    let (values, readers) = latest::empty();
    let readers = readers.map(|values| Reader {
        values,
        fault: fault.clone(),
    });
    (Publisher { values, fault }, readers)
}
