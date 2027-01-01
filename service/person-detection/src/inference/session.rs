use super::{Error, Input, Monitor, Observation, Policy, WorkerOptions, WorkerStats};
use super::{publication::Publication, worker::Worker};
use crate::{EVENT_HISTORY, Event, EventKind, Presence};
use detector::Detector;

/// Current detector result, presence policy state and retained counters.
#[derive(Clone, Copy, Debug)]
pub struct Snapshot {
    /// Current freshness-aware presence state.
    pub presence: Presence,
    /// Most recent valid inference observation, when available.
    pub latest: Option<Observation>,
    /// Cumulative inference worker counters.
    pub worker: WorkerStats,
    /// Number of inference or session failures.
    pub failures: u64,
    /// Total number of presence events emitted by the session.
    pub event_count: u64,
    /// Bounded recent presence event history.
    pub events: [Option<Event>; EVENT_HISTORY],
}

/// Owns the inference worker, alert policy, event history and publication for
/// one detection lifetime. The caller drives polling and delivers metadata.
pub struct Session {
    worker: Worker,
    monitor: Monitor,
    events: [Option<Event>; EVENT_HISTORY],
    event_count: u64,
    failures: u64,
    publication: Publication,
}
impl Session {
    /// Start the inference owner with the supplied detector, worker options and presence
    /// policy.
    pub fn start<D: Detector + 'static>(
        options: WorkerOptions,
        policy: Policy,
        initialize: impl FnOnce() -> Result<D, Error> + Send + 'static,
    ) -> Result<Self, Error> {
        let mut monitor = Monitor::new(policy)?;
        let publication = Publication::new()?;
        let worker = Worker::spawn(options, initialize)?;
        monitor.localization = worker.capabilities().localization;
        Ok(Self {
            worker,
            monitor,
            events: [None; EVENT_HISTORY],
            event_count: 0,
            failures: 0,
            publication,
        })
    }

    /// Maximum source image bytes that fit in the preallocated worker buffer.
    pub fn frame_capacity(&self) -> usize {
        self.worker.frame_capacity()
    }

    /// Return the current retained presence and inference snapshot.
    pub fn snapshot(&self) -> Snapshot {
        Snapshot {
            presence: self.monitor.presence(),
            latest: self.monitor.latest(),
            worker: self.worker.stats(),
            failures: self.failures,
            event_count: self.event_count,
            events: self.events,
        }
    }

    /// The current publication ID and encoded bytes, borrowed until the next poll.
    #[cfg(feature = "wire")]
    pub fn publication(&self) -> Option<(u64, &[u8])> {
        if self.stopped() {
            return None;
        }
        self.publication.metadata()
    }

    fn event(&mut self, event: Option<EventKind>, now_ms: u64) {
        if let Some(kind) = event {
            self.event_count = self.event_count.saturating_add(1);
            self.events[((self.event_count - 1) % EVENT_HISTORY as u64) as usize] = Some(Event {
                id: self.event_count,
                at_ms: now_ms,
                kind,
            });
        }
    }
    fn failed(&mut self, now_ms: u64) {
        self.failures = self.failures.saturating_add(1);
        let event = self.monitor.unavailable();
        self.event(event, now_ms);
    }

    /// Advance detection deadlines even when capture has no new frame.
    pub fn poll(&mut self, now_ms: u64, input: Option<Input<'_>>) {
        if self.stopped() {
            return;
        }
        if !self.worker.failed() {
            match self.worker.poll() {
                Ok(Some(observation)) => match self.monitor.observe(observation, now_ms) {
                    Ok(event) => self.event(event, now_ms),
                    Err(_) => self.failed(now_ms),
                },
                Ok(None) => {}
                Err(_) => self.failed(now_ms),
            }
            if !self.worker.failed()
                && input.is_some_and(|input| self.worker.offer(input, now_ms).is_err())
            {
                self.failed(now_ms);
            }
        }
        match self.monitor.tick(now_ms) {
            Ok(event) => self.event(event, now_ms),
            Err(_) => self.failed(now_ms),
        }
        let snapshot = self.snapshot();
        self.publication
            .update(&snapshot, self.worker.capabilities().localization, now_ms);
    }
    /// Request cancellation and join the worker, returning retirement failure.
    pub fn stop(&mut self) -> Result<(), Error> {
        let result = self.worker.stop();
        if result.is_err() {
            self.failures = self.failures.saturating_add(1);
        }
        self.monitor.unavailable();
        result
    }

    /// Whether the inference session has stopped.
    pub fn stopped(&self) -> bool {
        self.worker.stopped()
    }
}
