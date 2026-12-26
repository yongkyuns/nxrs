//! Optional assistance for the lifetime of the active GNSS session.
pub(super) mod source;

use gnss::aiding::{Aid, Artifact, Outcome, Product, SubmitError, TimeAid, TimeSample};
use source::{ArtifactCache, ArtifactRequest, DownloadedAssistance, MAX_ARTIFACT_BYTES};
use std::path::PathBuf;
use std::time::{Duration, Instant};

pub(super) const EXCHANGE_LIMIT: Duration = Duration::from_secs(12);
pub(super) const ARTIFACT_EXCHANGE_LIMIT: Duration = Duration::from_secs(45);
pub(super) const RETRY: Duration = Duration::from_secs(30);
const METERED_ATTEMPT_LIMIT: u8 = 2;
// Coarse-initialization policy, not a measurement of oscillator accuracy.
const SOURCE_ERROR_LIMIT: Duration = EXCHANGE_LIMIT;
const HINT_AGE: Duration = EXCHANGE_LIMIT;
const LOCAL_DRIFT_PPM: u32 = 1_000;
// Current qualified monotonic clocks can floor observations to 1 ms ticks.
const ELAPSED_ERROR_US: u64 = 1_000;

pub(crate) struct Config {
    pub product: Product,
    pub days: u8,
    pub cache: Option<PathBuf>,
    pub max_bytes: usize,
}

pub(super) struct Aiding<C = gnss::AidingHandle> {
    client: C,
    state: State,
    metered_attempts: u8,
    orbits: Option<Orbits>,
}

struct Orbits {
    request: ArtifactRequest,
    cache: Option<ArtifactCache>,
    load_cache: bool,
    // The one unsubmitted allocation, whether loaded or downloaded.
    payload: Option<Artifact>,
}

enum State {
    Source(Instant),
    Ready(TimeAid),
    Pending,
    // No further source work. An unsubmitted cache may still await local UTC.
    Done,
}

// A private test seam over the existing HAL client, with no dynamic dispatch.
pub(super) trait Client {
    fn submit(&mut self, aid: TimeAid) -> Result<(), SubmitError>;
    fn submit_artifact(
        &mut self,
        artifact: Artifact,
        time: TimeAid,
    ) -> Result<(), (SubmitError, Artifact)>;
    fn completion(&mut self) -> Option<Result<Outcome, SubmitError>>;
}

impl Client for gnss::AidingHandle {
    fn submit(&mut self, aid: TimeAid) -> Result<(), SubmitError> {
        self.try_submit(Aid::Time(aid))
    }

    fn completion(&mut self) -> Option<Result<Outcome, SubmitError>> {
        self.try_completion()
    }

    fn submit_artifact(
        &mut self,
        artifact: Artifact,
        time: TimeAid,
    ) -> Result<(), (SubmitError, Artifact)> {
        self.try_submit_artifact(artifact, time)
    }
}

impl Aiding {
    pub fn new(client: gnss::AidingHandle, now: Instant, config: Option<Config>) -> Option<Self> {
        let capabilities = client.capabilities();
        let orbits = match config {
            Some(config) => {
                let support = capabilities.artifact?;
                if !match config.product {
                    Product::Live => support.live,
                    Product::Predicted => support.predicted,
                } {
                    return None;
                }
                let max_bytes = support
                    .max_bytes
                    .min(config.max_bytes)
                    .min(MAX_ARTIFACT_BYTES);
                let request = ArtifactRequest {
                    format: support.format,
                    product: config.product,
                    horizon_days: config.days,
                    max_bytes,
                };
                request.encode().ok()?;
                Some(Orbits {
                    request,
                    cache: config
                        .cache
                        .and_then(|path| ArtifactCache::new(path, max_bytes).ok()),
                    load_cache: true,
                    payload: None,
                })
            }
            None if capabilities.time => None,
            None => return None,
        };
        Some(Self {
            client,
            state: State::Source(now),
            metered_attempts: 0,
            orbits,
        })
    }
}

impl<C: Client> Aiding<C> {
    pub fn query_at(&self, local_time: Option<TimeAid>) -> Option<Instant> {
        if self.can_use_cache(local_time) {
            return None;
        }
        match self.state {
            State::Source(at) => Some(at),
            _ => None,
        }
    }

    pub fn next_service(&self, poll: Instant, local_time: Option<TimeAid>) -> Option<Instant> {
        (matches!(self.state, State::Ready(_) | State::Pending) || self.can_use_cache(local_time))
            .then_some(poll)
    }

    fn can_use_cache(&self, local_time: Option<TimeAid>) -> bool {
        matches!(self.state, State::Source(_) | State::Done)
            && self
                .orbits
                .as_ref()
                .is_some_and(|orbits| orbits.payload.is_some())
            && local_time.is_some_and(|time| time.at(gnss::monotonic_us()).is_ok())
    }

    pub fn artifact_request(&self) -> Option<ArtifactRequest> {
        self.orbits
            .as_ref()
            .filter(|orbits| orbits.payload.is_none())
            .map(|orbits| orbits.request)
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

    pub fn offer(&mut self, downloaded: DownloadedAssistance, now: Instant) {
        if !matches!(self.state, State::Source(_)) {
            return;
        }
        if downloaded.artifact.is_some() && self.orbits.is_none() {
            return;
        }
        let limit = if downloaded.artifact.is_some() {
            ARTIFACT_EXCHANGE_LIMIT
        } else {
            EXCHANGE_LIMIT
        };
        let Some(time) = time_aid(
            downloaded.time,
            downloaded.started_us,
            downloaded.received_us,
            limit,
        ) else {
            self.unavailable(now);
            return;
        };
        if let Some(artifact) = downloaded.artifact {
            let Some(orbits) = &mut self.orbits else {
                return;
            };
            if artifact.format != orbits.request.format
                || artifact.product != orbits.request.product
                || artifact.data.is_empty()
                || artifact.data.len() > orbits.request.max_bytes
            {
                self.unavailable(now);
                return;
            }
            if let Some(cache) = &mut orbits.cache {
                // Persistence is optional; a usable download must survive cache I/O failure.
                let _ = cache.save(&artifact);
            }
            orbits.load_cache = false;
            orbits.payload = Some(artifact);
        }
        self.state = if self
            .orbits
            .as_ref()
            .is_some_and(|orbits| orbits.payload.is_none())
        {
            self.retry(now)
        } else {
            State::Ready(time)
        };
    }

    pub fn service(&mut self, now: Instant, receiver_has_time: bool, local_time: Option<TimeAid>) {
        if let Some(orbits) = &mut self.orbits {
            if std::mem::take(&mut orbits.load_cache) {
                orbits.payload = orbits
                    .cache
                    .as_ref()
                    .and_then(|cache| cache.load(&orbits.request).ok());
            }
        }
        // Receiver UTC only retires a time seed. It says nothing about orbit aiding.
        if receiver_has_time && self.orbits.is_none() && !matches!(self.state, State::Pending) {
            self.state = State::Done;
            return;
        }
        if self.can_use_cache(local_time) {
            self.submit(local_time.unwrap(), true, now);
        }
        match self.state {
            State::Ready(time) => self.submit(time, false, now),
            State::Pending => {
                if let Some(result) = self.client.completion() {
                    self.complete(result, now);
                    if receiver_has_time && self.orbits.is_none() {
                        self.state = State::Done;
                    }
                }
            }
            State::Source(_) | State::Done => {}
        }
    }

    // Local hints are requalified on every retry. Network hints retain their
    // receipt stamp; an expired network hint discards its payload and retries.
    fn submit(&mut self, time: TimeAid, local: bool, now: Instant) {
        let result = if let Some(orbits) = &mut self.orbits {
            let artifact = orbits.payload.take().expect("ready orbital assistance");
            match self.client.submit_artifact(artifact, time) {
                Err((error, artifact))
                    if error == SubmitError::Busy || (local && error == SubmitError::Expired) =>
                {
                    orbits.payload = Some(artifact);
                    return;
                }
                result => result.map_err(|(error, _)| error),
            }
        } else {
            self.client.submit(time)
        };
        match result {
            Ok(()) => self.state = State::Pending,
            Err(SubmitError::Busy) => {}
            Err(error) => self.complete(Err(error), now),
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

fn time_aid(
    sample: TimeSample,
    start_us: u64,
    received_us: u64,
    limit: Duration,
) -> Option<TimeAid> {
    let elapsed = Duration::from_micros(received_us.checked_sub(start_us)?);
    if sample.uncertainty > SOURCE_ERROR_LIMIT || elapsed > limit {
        return None;
    }
    sample
        .into_aid(
            start_us,
            received_us,
            ELAPSED_ERROR_US,
            HINT_AGE,
            LOCAL_DRIFT_PPM,
        )
        .ok()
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
        artifacts: Vec<(Vec<u8>, TimeAid, usize)>,
    }

    impl Client for Receiver {
        fn submit(&mut self, aid: TimeAid) -> Result<(), SubmitError> {
            self.offered.push(aid);
            self.admission.pop_front().expect("one submission per turn")
        }

        fn completion(&mut self) -> Option<Result<Outcome, SubmitError>> {
            self.result.take()
        }

        fn submit_artifact(
            &mut self,
            artifact: Artifact,
            time: TimeAid,
        ) -> Result<(), (SubmitError, Artifact)> {
            self.artifacts.push((
                artifact.data.to_vec(),
                time,
                artifact.data.as_ptr() as usize,
            ));
            self.admission
                .pop_front()
                .expect("one artifact submission per turn")
                .map_err(|error| (error, artifact))
        }
    }

    fn seed(now: Instant) -> Aiding<Receiver> {
        Aiding {
            client: Receiver::default(),
            state: State::Source(now),
            metered_attempts: 0,
            orbits: None,
        }
    }

    fn sample() -> TimeSample {
        TimeSample {
            unix_time_ms: 1_800_000_000_000,
            uncertainty: Duration::from_millis(10),
        }
    }

    fn orbit(now: Instant, product: Product) -> Aiding<Receiver> {
        let mut aiding = seed(now);
        aiding.orbits = Some(Orbits {
            request: ArtifactRequest {
                format: gnss::aiding::FormatId(*b"TST2"),
                product,
                horizon_days: if product == Product::Predicted { 7 } else { 0 },
                max_bytes: 128,
            },
            cache: None,
            load_cache: true,
            payload: None,
        });
        aiding
    }

    fn offer_time(
        aiding: &mut Aiding<Receiver>,
        sample: TimeSample,
        started_us: u64,
        received_us: u64,
        now: Instant,
    ) {
        aiding.offer(
            DownloadedAssistance {
                artifact: None,
                time: sample,
                started_us,
                received_us,
            },
            now,
        );
    }

    fn downloaded(request: ArtifactRequest) -> DownloadedAssistance {
        DownloadedAssistance {
            artifact: Some(Artifact {
                format: request.format,
                product: request.product,
                data: vec![1, 2, 3, 4].into_boxed_slice(),
            }),
            time: sample(),
            started_us: 10_000,
            received_us: 20_000,
        }
    }

    #[test]
    fn both_products_survive_receiver_utc_and_busy_without_copying_or_restamping() {
        let now = Instant::now();
        for product in [Product::Live, Product::Predicted] {
            let mut aiding = orbit(now, product);
            aiding.service(now, true, None);
            let request = aiding.artifact_request().unwrap();
            aiding.offer(downloaded(request), now);
            aiding
                .client
                .admission
                .extend([Err(SubmitError::Busy), Ok(())]);
            aiding.service(now, true, None);
            aiding.service(now + Duration::from_secs(1), true, None);
            assert_eq!(aiding.client.artifacts.len(), 2);
            assert_eq!(aiding.client.artifacts[0], aiding.client.artifacts[1]);
            assert_eq!(aiding.client.artifacts[1].1.observed_at_us, 20_000);
            assert!(aiding.client.offered.is_empty());
            aiding.client.result = Some(Ok(Outcome::Unconfirmed));
            aiding.service(now, true, None);
            assert!(aiding.query_at(None).is_none());
            assert!(aiding.next_service(now, None).is_none());
        }
    }

    #[test]
    fn predicted_download_is_reloaded_with_fresh_time_and_expired_data_requests_refresh() {
        let now = Instant::now();
        let folder =
            std::env::temp_dir().join(format!("nxrs-tracker-aiding-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let path = folder.join("prediction");
        let mut first = orbit(now, Product::Predicted);
        first.orbits.as_mut().unwrap().cache = Some(ArtifactCache::new(&path, 128).unwrap());
        first.offer(downloaded(first.artifact_request().unwrap()), now);
        let mut next = orbit(now, Product::Predicted);
        next.orbits.as_mut().unwrap().cache = Some(ArtifactCache::new(&path, 128).unwrap());
        next.service(now, true, None);
        assert_eq!(
            next.artifact_request(),
            None,
            "cached bytes need only a fresh time source"
        );
        offer_time(&mut next, sample(), 700_000, 800_000, now);
        next.client
            .admission
            .extend([Err(SubmitError::Busy), Err(SubmitError::Expired)]);
        next.service(now, true, None);
        next.service(now, true, None);
        assert_eq!(next.client.artifacts.len(), 2);
        assert_eq!(next.client.artifacts[0], next.client.artifacts[1]);
        assert_eq!(next.client.artifacts[0].0, [1, 2, 3, 4]);
        assert_eq!(next.client.artifacts[0].1.observed_at_us, 800_000);
        assert_eq!(next.query_at(None), Some(now + RETRY));
        assert_eq!(next.artifact_request().unwrap().product, Product::Predicted);
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn cached_prediction_needs_current_qualified_time_and_busy_rechecks_it() {
        let now = Instant::now();
        let origin = gnss::monotonic_us();
        let folder =
            std::env::temp_dir().join(format!("nxrs-tracker-local-aiding-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let path = folder.join("prediction");
        let mut aiding = orbit(now, Product::Predicted);
        let mut cache = ArtifactCache::new(&path, 128).unwrap();
        cache
            .save(downloaded(aiding.artifact_request().unwrap()).artifact.as_ref().unwrap())
            .unwrap();
        aiding.orbits.as_mut().unwrap().cache = Some(cache);

        // Loading a valid cache does not make an unknown clock trustworthy.
        aiding.service(now, true, None);
        assert!(aiding.client.artifacts.is_empty());
        assert_eq!(aiding.query_at(None), Some(now));
        assert_eq!(aiding.next_service(now, None), None);
        let local = TimeAid {
            unix_time_ms: sample().unix_time_ms,
            observed_at_us: gnss::monotonic_us(),
            uncertainty: Duration::from_millis(4),
            max_age: Duration::from_secs(5),
            drift_ppm: 101,
        };
        aiding
            .client
            .admission
            .extend([Err(SubmitError::Busy), Err(SubmitError::Expired), Ok(())]);
        aiding.service(now, true, Some(local));
        assert_eq!(
            aiding.query_at(Some(local)),
            None,
            "no redundant time query"
        );
        assert_eq!(aiding.next_service(now, Some(local)), Some(now));

        let expired = TimeAid {
            observed_at_us: origin,
            max_age: Duration::from_nanos(1),
            ..local
        };
        assert_eq!(expired.at(gnss::monotonic_us()), Err(SubmitError::Expired));
        for unavailable in [
            None,
            Some(expired),
            Some(TimeAid {
                observed_at_us: u64::MAX,
                ..local
            }),
        ] {
            aiding.service(now, true, unavailable);
            assert_eq!(aiding.client.artifacts.len(), 1);
            assert_eq!(aiding.next_service(now, unavailable), None);
            assert_eq!(aiding.query_at(unavailable), Some(now));
        }

        let renewed = TimeAid {
            observed_at_us: gnss::monotonic_us(),
            ..local
        };
        aiding.service(now, true, Some(renewed));
        assert_eq!(aiding.client.artifacts.len(), 2);
        assert_eq!(aiding.client.artifacts[1].1, renewed);
        // A reference can expire between the app check and HAL admission.
        // Expired admission returned the allocation; no receiver work began.
        assert!(aiding.orbits.as_ref().unwrap().payload.is_some());
        let latest = TimeAid {
            observed_at_us: gnss::monotonic_us(),
            ..local
        };
        aiding.service(now, true, Some(latest));
        assert_eq!(aiding.client.artifacts.len(), 3);
        assert_eq!(aiding.client.artifacts[2].1, latest);
        assert_eq!(
            aiding.client.artifacts[0].2, aiding.client.artifacts[2].2,
            "busy and expired admission must return the same cache allocation"
        );
        assert_eq!(aiding.metered_attempts, 0);
        assert_eq!(aiding.query_at(None), None);
        aiding.client.result = Some(Ok(Outcome::Unconfirmed));
        aiding.service(now, true, None);
        assert_eq!(aiding.next_service(now, None), None);
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn bad_downloads_do_not_reach_receiver_and_metered_budget_survives_restart() {
        let now = Instant::now();
        let mut aiding = orbit(now, Product::Live);
        aiding.source_started(true);
        let mut reply = downloaded(aiding.artifact_request().unwrap());
        reply.received_us = reply.started_us + 45_000_001;
        aiding.offer(reply, now);
        assert_eq!(aiding.query_at(None), Some(now + RETRY));
        aiding.source_started(true);
        aiding.source_restarted(now + RETRY);
        aiding.service(now + RETRY, true, None);
        assert!(aiding.query_at(None).is_none());
        assert!(aiding.client.artifacts.is_empty());

        let mut cached = orbit(now, Product::Predicted);
        cached.orbits.as_mut().unwrap().payload =
            downloaded(cached.artifact_request().unwrap()).artifact;
        for _ in 0..2 {
            cached.source_started(true);
            offer_time(&mut cached, sample(), 2, 1, now);
        }
        // No service wake remains after the final rejected time response.
        assert!(cached.query_at(None).is_none());
        assert!(cached.next_service(now, None).is_none());
        assert!(cached.orbits.as_ref().unwrap().payload.is_some());
        // Spending the network budget does not retire a later local source.
        cached.orbits.as_mut().unwrap().load_cache = false;
        let local = TimeAid {
            unix_time_ms: sample().unix_time_ms,
            observed_at_us: gnss::monotonic_us(),
            uncertainty: Duration::from_millis(4),
            max_age: Duration::from_secs(5),
            drift_ppm: 101,
        };
        cached.client.admission.push_back(Ok(()));
        cached.service(now, true, Some(local));
        assert_eq!(cached.client.artifacts.len(), 1);
        assert_eq!(cached.metered_attempts, 2);
        assert_eq!(cached.query_at(Some(local)), None);
    }

    #[test]
    fn final_metered_attempt_can_deliver_a_valid_seed() {
        let now = Instant::now();
        let mut seed = seed(now);
        seed.source_started(true);
        seed.unavailable(now);
        assert_eq!(seed.query_at(None), Some(now + RETRY));
        seed.source_started(true);
        assert_eq!(seed.query_at(None), Some(now + RETRY));
        offer_time(&mut seed, sample(), 100_000, 200_000, now + RETRY);
        seed.client
            .admission
            .extend([Err(SubmitError::Busy), Ok(())]);
        seed.service(now + RETRY, false, None);
        seed.service(now + RETRY, false, None);
        assert_eq!(seed.client.offered.len(), 2);
        assert_eq!(seed.client.offered[0], seed.client.offered[1]);
        assert_eq!(seed.query_at(None), None);
        seed.client.result = Some(Ok(Outcome::Unconfirmed));
        seed.service(now + RETRY, false, None);
        assert_eq!(seed.next_service(now, None), None);
        seed.unavailable(now + 2 * RETRY);
        assert_eq!(seed.query_at(None), None);
    }

    #[test]
    fn source_failure_spends_two_metered_attempts_but_unmetered_retries_continue() {
        let now = Instant::now();
        for invalid_reply in [false, true] {
            let mut seed = seed(now);
            for attempt in 1..=2 {
                seed.source_started(true);
                if invalid_reply {
                    offer_time(&mut seed, sample(), 2, 1, now);
                } else {
                    seed.unavailable(now);
                }
                assert_eq!(seed.query_at(None), (attempt < 2).then_some(now + RETRY));
            }
            offer_time(&mut seed, sample(), 0, 1_000, now + RETRY);
            assert!(seed.client.offered.is_empty());
            assert_eq!(seed.next_service(now, None), None);
        }
        let mut seed = seed(now);
        for _ in 0..3 {
            seed.source_started(false);
            seed.unavailable(now);
            assert_eq!(seed.query_at(None), Some(now + RETRY));
        }
    }

    #[test]
    fn transport_restart_preserves_spent_attempts_and_receiver_work() {
        let now = Instant::now();
        let mut source = seed(now);
        source.source_restarted(now);
        assert_eq!(source.query_at(None), Some(now));
        source.source_started(true);
        source.source_restarted(now);
        assert_eq!(source.query_at(None), Some(now + RETRY));
        source.source_started(true);
        source.source_restarted(now + RETRY);
        assert_eq!(source.query_at(None), None);
        source.source_restarted(now + 2 * RETRY);
        assert_eq!(source.query_at(None), None);

        let mut seed = seed(now);
        seed.source_started(true);
        offer_time(&mut seed, sample(), 0, 1_000, now);
        seed.source_restarted(now);
        assert_eq!(seed.next_service(now, None), Some(now));
        seed.client.admission.push_back(Ok(()));
        seed.service(now, false, None);
        seed.source_restarted(now);
        assert_eq!(seed.next_service(now, None), Some(now));
        seed.client.result = Some(Ok(Outcome::Unconfirmed));
        seed.service(now, false, None);
        assert_eq!(seed.client.offered.len(), 1);
        assert_eq!(seed.query_at(None), None);
    }

    #[test]
    fn busy_preserves_receipt_and_completion_reconciles_without_a_live_transport() {
        let now = Instant::now();
        let mut seed = seed(now);
        seed.client
            .admission
            .extend([Err(SubmitError::Busy), Ok(())]);
        offer_time(&mut seed, sample(), 100_000, 200_000, now);
        seed.service(now, false, None);
        seed.service(now + Duration::from_secs(1), false, None);
        assert_eq!(seed.client.offered.len(), 2);
        assert_eq!(seed.client.offered[0], seed.client.offered[1]);
        assert_eq!(seed.client.offered[1].observed_at_us, 200_000);
        let poll = now + Duration::from_secs(2);
        assert_eq!(seed.next_service(poll, None), Some(poll));
        assert_eq!(seed.query_at(None), None);
        seed.service(poll, false, None);
        assert_eq!(seed.next_service(poll, None), Some(poll));
        seed.client.result = Some(Ok(Outcome::Unconfirmed));
        seed.service(poll, false, None);
        assert_eq!(seed.next_service(poll, None), None);
        assert_eq!(seed.query_at(None), None);
        seed.service(poll + Duration::from_secs(60), false, None);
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
                offer_time(&mut seed, sample(), 0, 1_000, now);
                seed.service(now, false, None);
                seed.client.result = Some(result);
                seed.service(now, false, None);
                assert_eq!(seed.query_at(None), (!metered).then_some(now + RETRY));
            }
        }
        for error in [
            SubmitError::Stopped,
            SubmitError::Io,
            SubmitError::Unsupported,
        ] {
            let mut seed = seed(now);
            seed.client.admission.push_back(Err(error));
            offer_time(&mut seed, sample(), 0, 1_000, now);
            seed.service(now, false, None);
            assert_eq!(seed.query_at(None), None);
            assert_eq!(seed.next_service(now, None), None);
        }
    }

    #[test]
    fn source_policy_rejects_unknown_or_excessive_error_and_long_or_reversed_exchange() {
        let now = Instant::now();
        let mut seed = seed(now);
        seed.unavailable(now);
        assert_eq!(seed.query_at(None), Some(now + RETRY));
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
            offer_time(&mut seed, sample, start, receipt, now);
            assert_eq!(seed.query_at(None), Some(now + RETRY));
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
                offer_time(&mut seed, sample(), 0, 1_000, now);
            }
            seed.service(now, true, None);
            assert_eq!(seed.query_at(None), None);
            assert_eq!(seed.next_service(now, None), None);
            assert!(seed.client.offered.is_empty());
            offer_time(&mut seed, sample(), 1_000, 2_000, now);
            seed.unavailable(now);
            seed.source_restarted(now);
            seed.service(now + RETRY, false, None);
            assert_eq!(seed.query_at(None), None);
            assert_eq!(seed.next_service(now, None), None);
            assert!(seed.client.offered.is_empty());
        }
    }

    #[test]
    fn receiver_utc_keeps_pending_completion_and_late_replies_do_not_replace_it() {
        let now = Instant::now();
        let mut seed = seed(now);
        seed.client.admission.push_back(Ok(()));
        offer_time(&mut seed, sample(), 0, 1_000, now);
        seed.service(now, false, None);
        seed.service(now, true, None);
        offer_time(&mut seed, sample(), 1_000, 2_000, now);
        seed.unavailable(now);
        assert_eq!(seed.query_at(None), None);
        assert_eq!(seed.next_service(now, None), Some(now));
        seed.client.result = Some(Ok(Outcome::TimedOut));
        seed.service(now, true, None);
        assert!(seed.client.result.is_none());
        assert_eq!(seed.query_at(None), None);
        assert_eq!(seed.next_service(now, None), None);
        assert_eq!(seed.client.offered.len(), 1);
    }
}
