//! Timestamped latest values with a retained terminal failure.
use crate::latest;
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc,
};
use std::time::{Duration, Instant};

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Reading<T> {
    Waiting,
    Live(T),
    Stale,
    Fault,
}

#[derive(Clone, Copy)]
pub struct Received<T> {
    pub value: T,
    pub at: Instant,
}

/// One source lifetime. Startup and joined teardown can mark the same state as
/// its exclusive publisher without competing for the latest-value writer.
#[derive(Default)]
struct Flags {
    failed: AtomicBool,
    stale: AtomicBool,
}
#[derive(Clone, Default)]
pub struct SourceState(Arc<Flags>);
impl SourceState {
    pub fn fail(&self) -> bool {
        !self.0.failed.swap(true, Ordering::AcqRel)
    }
    pub fn failed(&self) -> bool {
        self.0.failed.load(Ordering::Acquire)
    }
    /// An explicit stale indication, independently of the last receipt time.
    pub fn set_stale(&self, stale: bool) {
        self.0.stale.store(stale, Ordering::Release);
    }
    pub fn stale(&self) -> bool {
        self.0.stale.load(Ordering::Acquire)
    }
}

pub struct Publisher<T: Copy + Send, const READERS: usize> {
    values: latest::Publisher<Option<Received<T>>, READERS>,
    fault: SourceState,
}

impl<T: Copy + Send, const READERS: usize> Publisher<T, READERS> {
    pub fn state(&self) -> SourceState {
        self.fault.clone()
    }
    pub fn fail(&self) -> bool {
        self.fault.fail()
    }
    pub fn publish(&mut self, value: T, at: Instant) {
        if !self.fault.failed() {
            self.values.publish(Some(Received { value, at }));
        }
    }
}

pub struct Reader<T: Copy + Send> {
    values: latest::Reader<Option<Received<T>>>,
    fault: SourceState,
}

impl<T: Copy + Send> Reader<T> {
    pub fn read(&mut self, now: Instant, fresh_for: Duration) -> Reading<T> {
        self.read_with(now, |_| fresh_for)
    }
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
