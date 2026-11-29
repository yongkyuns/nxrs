//! One external UTC seed for the lifetime of the active GNSS session.
use gnss::aiding::{Aid, Outcome, SubmitError, TimeAid};
use navigation::aiding::TimeSample;
use std::time::{Duration, Instant};

pub(super) const EXCHANGE_LIMIT: Duration = Duration::from_secs(12);
pub(super) const RETRY: Duration = Duration::from_secs(30);
const METERED_ATTEMPT_LIMIT: u8 = 2;
// Coarse-initialization policy, not a measurement of oscillator accuracy.
const SOURCE_ERROR_LIMIT: Duration = EXCHANGE_LIMIT;
const HINT_AGE: Duration = EXCHANGE_LIMIT;
const LOCAL_DRIFT_PPM: u32 = 1_000;
// Current qualified monotonic clocks can floor observations to 1 ms ticks.
const ELAPSED_ERROR_US: u64 = 1_000;

pub(super) struct TimeSeed<C = gnss::AidingHandle> {
    client: C,
    state: State,
    metered_attempts: u8,
}

enum State {
    Source(Instant),
    Ready(TimeAid),
    Pending,
    Done,
}

// A private test seam over the existing HAL client, with no dynamic dispatch.
pub(super) trait Client {
    fn submit(&mut self, aid: TimeAid) -> Result<(), SubmitError>;
    fn completion(&mut self) -> Option<Result<Outcome, SubmitError>>;
}

impl Client for gnss::AidingHandle {
    fn submit(&mut self, aid: TimeAid) -> Result<(), SubmitError> {
        self.try_submit(Aid::Time(aid))
    }

    fn completion(&mut self) -> Option<Result<Outcome, SubmitError>> {
        self.try_completion()
    }
}

impl TimeSeed {
    pub fn new(client: gnss::AidingHandle, now: Instant) -> Option<Self> {
        client.capabilities().time.then_some(Self {
            client,
            state: State::Source(now),
            metered_attempts: 0,
        })
    }
}

impl<C: Client> TimeSeed<C> {
    pub fn query_at(&self) -> Option<Instant> {
        match self.state {
            State::Source(at) => Some(at),
            _ => None,
        }
    }

    pub fn next_service(&self, poll: Instant) -> Option<Instant> {
        matches!(self.state, State::Ready(_) | State::Pending).then_some(poll)
    }

    pub fn source_started(&mut self, metered: bool) {
        if metered && matches!(self.state, State::Source(_)) {
            // Keep the final admitted exchange live; apply the limit on retry.
            self.metered_attempts = self.metered_attempts.saturating_add(1);
        }
    }

    pub fn source_restarted(&mut self, now: Instant) {
        // A replaced transport cannot restore a spent network attempt.
        if self.metered_attempts != 0 {
            self.unavailable(now);
        }
    }

    pub fn unavailable(&mut self, now: Instant) {
        if matches!(self.state, State::Source(_)) {
            self.state = self.retry(now);
        }
    }

    pub fn offer(&mut self, sample: TimeSample, start_us: u64, received_us: u64, now: Instant) {
        if !matches!(self.state, State::Source(_)) {
            return;
        }
        let elapsed = received_us.checked_sub(start_us).map(Duration::from_micros);
        let aid = (sample.uncertainty <= SOURCE_ERROR_LIMIT
            && elapsed.is_some_and(|elapsed| elapsed <= EXCHANGE_LIMIT))
        .then(|| {
            sample.into_aid(
                start_us,
                received_us,
                ELAPSED_ERROR_US,
                HINT_AGE,
                LOCAL_DRIFT_PPM,
            )
        })
        .transpose();
        self.state = match aid {
            Ok(Some(aid)) => State::Ready(aid),
            _ => self.retry(now),
        };
    }

    pub fn service(&mut self, now: Instant, receiver_has_time: bool) {
        if receiver_has_time && !matches!(self.state, State::Pending) {
            self.state = State::Done;
            return;
        }
        match self.state {
            State::Ready(aid) => match self.client.submit(aid) {
                Ok(()) => self.state = State::Pending,
                // Keep the original receipt stamp and uncertainty while busy.
                Err(SubmitError::Busy) => {}
                Err(error) => self.complete(Err(error), now),
            },
            State::Pending => {
                if let Some(result) = self.client.completion() {
                    self.complete(result, now);
                    if receiver_has_time {
                        self.state = State::Done;
                    }
                }
            }
            _ => {}
        }
    }

    fn complete(&mut self, result: Result<Outcome, SubmitError>, now: Instant) {
        self.state = match result {
            Ok(Outcome::Accepted | Outcome::Unconfirmed | Outcome::Cancelled)
            | Err(SubmitError::Unsupported | SubmitError::Stopped | SubmitError::Io) => State::Done,
            _ => self.retry(now),
        };
    }

    fn retry(&self, now: Instant) -> State {
        if self.metered_attempts >= METERED_ATTEMPT_LIMIT {
            State::Done
        } else {
            State::Source(now + RETRY)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::VecDeque;

    #[derive(Default)]
    struct Receiver {
        admission: VecDeque<Result<(), SubmitError>>,
        result: Option<Result<Outcome, SubmitError>>,
        offered: Vec<TimeAid>,
    }

    impl Client for Receiver {
        fn submit(&mut self, aid: TimeAid) -> Result<(), SubmitError> {
            self.offered.push(aid);
            self.admission.pop_front().expect("one submission per turn")
        }

        fn completion(&mut self) -> Option<Result<Outcome, SubmitError>> {
            self.result.take()
        }
    }

    fn seed(now: Instant) -> TimeSeed<Receiver> {
        TimeSeed {
            client: Receiver::default(),
            state: State::Source(now),
            metered_attempts: 0,
        }
    }

    fn sample() -> TimeSample {
        TimeSample {
            unix_time_ms: 1_800_000_000_000,
            uncertainty: Duration::from_millis(10),
        }
    }

    #[test]
    fn final_metered_attempt_can_deliver_a_valid_seed() {
        let now = Instant::now();
        let mut seed = seed(now);
        seed.source_started(true);
        seed.unavailable(now);
        assert_eq!(seed.query_at(), Some(now + RETRY));
        seed.source_started(true);
        assert_eq!(seed.query_at(), Some(now + RETRY));
        seed.offer(sample(), 100_000, 200_000, now + RETRY);
        seed.client
            .admission
            .extend([Err(SubmitError::Busy), Ok(())]);
        seed.service(now + RETRY, false);
        seed.service(now + RETRY, false);
        assert_eq!(seed.client.offered.len(), 2);
        assert_eq!(seed.client.offered[0], seed.client.offered[1]);
        assert_eq!(seed.query_at(), None);
        seed.client.result = Some(Ok(Outcome::Unconfirmed));
        seed.service(now + RETRY, false);
        assert_eq!(seed.next_service(now), None);
        seed.unavailable(now + 2 * RETRY);
        assert_eq!(seed.query_at(), None);
    }

    #[test]
    fn source_failure_spends_two_metered_attempts_but_unmetered_retries_continue() {
        let now = Instant::now();
        for invalid_reply in [false, true] {
            let mut seed = seed(now);
            for attempt in 1..=2 {
                seed.source_started(true);
                if invalid_reply {
                    seed.offer(sample(), 2, 1, now);
                } else {
                    seed.unavailable(now);
                }
                assert_eq!(seed.query_at(), (attempt < 2).then_some(now + RETRY));
            }
            seed.offer(sample(), 0, 1_000, now + RETRY);
            assert!(seed.client.offered.is_empty());
            assert_eq!(seed.next_service(now), None);
        }
        let mut seed = seed(now);
        for _ in 0..3 {
            seed.source_started(false);
            seed.unavailable(now);
            assert_eq!(seed.query_at(), Some(now + RETRY));
        }
    }

    #[test]
    fn transport_restart_preserves_spent_attempts_and_receiver_work() {
        let now = Instant::now();
        let mut source = seed(now);
        source.source_restarted(now);
        assert_eq!(source.query_at(), Some(now));
        source.source_started(true);
        source.source_restarted(now);
        assert_eq!(source.query_at(), Some(now + RETRY));
        source.source_started(true);
        source.source_restarted(now + RETRY);
        assert_eq!(source.query_at(), None);
        source.source_restarted(now + 2 * RETRY);
        assert_eq!(source.query_at(), None);

        let mut seed = seed(now);
        seed.source_started(true);
        seed.offer(sample(), 0, 1_000, now);
        seed.source_restarted(now);
        assert_eq!(seed.next_service(now), Some(now));
        seed.client.admission.push_back(Ok(()));
        seed.service(now, false);
        seed.source_restarted(now);
        assert_eq!(seed.next_service(now), Some(now));
        seed.client.result = Some(Ok(Outcome::Unconfirmed));
        seed.service(now, false);
        assert_eq!(seed.client.offered.len(), 1);
        assert_eq!(seed.query_at(), None);
    }

    #[test]
    fn busy_preserves_receipt_and_completion_reconciles_without_a_live_transport() {
        let now = Instant::now();
        let mut seed = seed(now);
        seed.client
            .admission
            .extend([Err(SubmitError::Busy), Ok(())]);
        seed.offer(sample(), 100_000, 200_000, now);
        seed.service(now, false);
        seed.service(now + Duration::from_secs(1), false);
        assert_eq!(seed.client.offered.len(), 2);
        assert_eq!(seed.client.offered[0], seed.client.offered[1]);
        assert_eq!(seed.client.offered[1].observed_at_us, 200_000);
        let poll = now + Duration::from_secs(2);
        assert_eq!(seed.next_service(poll), Some(poll));
        assert_eq!(seed.query_at(), None);
        seed.service(poll, false);
        assert_eq!(seed.next_service(poll), Some(poll));
        seed.client.result = Some(Ok(Outcome::Unconfirmed));
        seed.service(poll, false);
        assert_eq!(seed.next_service(poll), None);
        assert_eq!(seed.query_at(), None);
        seed.service(poll + Duration::from_secs(60), false);
        assert_eq!(seed.client.offered.len(), 2);
    }

    #[test]
    fn optional_failures_retry_and_retired_receivers_stop_the_seed_path() {
        let now = Instant::now();
        for metered in [false, true] {
            for result in [
                Ok(Outcome::TimedOut),
                Ok(Outcome::Rejected(gnss::aiding::Rejection::NotReady)),
                Err(SubmitError::Expired),
                Err(SubmitError::InvalidInput),
            ] {
                let mut seed = seed(now);
                seed.source_started(metered);
                seed.unavailable(now);
                seed.source_started(metered);
                seed.client.admission.push_back(Ok(()));
                seed.offer(sample(), 0, 1_000, now);
                seed.service(now, false);
                seed.client.result = Some(result);
                seed.service(now, false);
                assert_eq!(seed.query_at(), (!metered).then_some(now + RETRY));
            }
        }
        for error in [
            SubmitError::Stopped,
            SubmitError::Io,
            SubmitError::Unsupported,
        ] {
            let mut seed = seed(now);
            seed.client.admission.push_back(Err(error));
            seed.offer(sample(), 0, 1_000, now);
            seed.service(now, false);
            assert_eq!(seed.query_at(), None);
            assert_eq!(seed.next_service(now), None);
        }
    }

    #[test]
    fn source_policy_rejects_unknown_or_excessive_error_and_long_or_reversed_exchange() {
        let now = Instant::now();
        let mut seed = seed(now);
        seed.unavailable(now);
        assert_eq!(seed.query_at(), Some(now + RETRY));
        for (sample, start, receipt) in [
            (
                TimeSample {
                    uncertainty: SOURCE_ERROR_LIMIT + Duration::from_millis(1),
                    ..sample()
                },
                0,
                1,
            ),
            (sample(), 0, 12_000_001),
            (sample(), 2, 1),
        ] {
            seed.offer(sample, start, receipt, now);
            assert_eq!(seed.query_at(), Some(now + RETRY));
            assert!(seed.client.offered.is_empty());
        }
    }

    #[test]
    fn receiver_utc_retires_source_or_ready_hint_and_late_replies_cannot_restart_it() {
        let now = Instant::now();
        for ready in [false, true] {
            let mut seed = seed(now);
            seed.source_started(true);
            seed.unavailable(now);
            seed.source_started(true);
            if ready {
                seed.offer(sample(), 0, 1_000, now);
            }
            seed.service(now, true);
            assert_eq!(seed.query_at(), None);
            assert_eq!(seed.next_service(now), None);
            assert!(seed.client.offered.is_empty());
            seed.offer(sample(), 1_000, 2_000, now);
            seed.unavailable(now);
            seed.source_restarted(now);
            seed.service(now + RETRY, false);
            assert_eq!(seed.query_at(), None);
            assert_eq!(seed.next_service(now), None);
            assert!(seed.client.offered.is_empty());
        }
    }

    #[test]
    fn receiver_utc_keeps_pending_completion_and_late_replies_do_not_replace_it() {
        let now = Instant::now();
        let mut seed = seed(now);
        seed.client.admission.push_back(Ok(()));
        seed.offer(sample(), 0, 1_000, now);
        seed.service(now, false);
        seed.service(now, true);
        seed.offer(sample(), 1_000, 2_000, now);
        seed.unavailable(now);
        assert_eq!(seed.query_at(), None);
        assert_eq!(seed.next_service(now), Some(now));
        seed.client.result = Some(Ok(Outcome::TimedOut));
        seed.service(now, true);
        assert!(seed.client.result.is_none());
        assert_eq!(seed.query_at(), None);
        assert_eq!(seed.next_service(now), None);
        assert_eq!(seed.client.offered.len(), 1);
    }
}
