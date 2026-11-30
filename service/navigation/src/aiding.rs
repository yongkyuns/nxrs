//! Bounded assistance acquisition, predicted-data reuse and causal time hints.
mod artifact;
pub use artifact::{
    ArtifactCache, ArtifactRequest, AssistanceDownload, AssistanceReply, DownloadedAssistance,
    ARTIFACT_HEADER_BYTES, ARTIFACT_REQUEST_BYTES, MAX_ARTIFACT_BYTES,
};

use ::gnss::aiding::{SubmitError, TimeAid};
use std::time::Duration;

/// UTC sampled after the peer receives the authenticated request.
///
/// `uncertainty` is an explicit absolute error bound for `unix_time_ms`, including
/// source clock error and timestamp quantization. A clock with unknown accuracy
/// cannot supply this sample.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TimeSample {
    pub unix_time_ms: i64,
    pub uncertainty: Duration,
}

impl TimeSample {
    /// Enclose the unknown response delay with the entire request/response time.
    ///
    /// The caller must correlate one response with its request and ensure the
    /// peer sampled UTC after receiving that request. One fresh authenticated
    /// connection carrying one query and response satisfies that correlation.
    /// Stamp immediately before writing the request and after receiving the
    /// complete response with `gnss::monotonic_us()` in the same boot lifetime.
    ///
    /// `elapsed_error_us` bounds how much timestamp resolution and conversion
    /// can understate the elapsed time. For timestamps floored to 1 ms ticks,
    /// supply 1_000 us; microsecond units alone do not establish that resolution.
    /// The caller bounds exchange duration and acceptable error. `max_age` and
    /// `drift_ppm` describe local holdover; retain the returned receipt stamp when
    /// retrying admission. This does not synchronize or replace a local clock.
    pub fn into_aid(
        self,
        request_started_us: u64,
        received_us: u64,
        elapsed_error_us: u64,
        max_age: Duration,
        drift_ppm: u32,
    ) -> Result<TimeAid, SubmitError> {
        if max_age.is_zero() {
            return Err(SubmitError::InvalidInput);
        }
        let elapsed_us = received_us
            .checked_sub(request_started_us)
            .and_then(|elapsed| elapsed.checked_add(elapsed_error_us))
            .ok_or(SubmitError::InvalidInput)?;
        let drift_us = elapsed_us
            .checked_mul(u64::from(drift_ppm))
            .ok_or(SubmitError::InvalidInput)?
            .div_ceil(1_000_000);
        let delay_us = elapsed_us
            .checked_add(drift_us)
            .ok_or(SubmitError::InvalidInput)?;
        let uncertainty = self
            .uncertainty
            .checked_add(Duration::from_micros(delay_us))
            .ok_or(SubmitError::InvalidInput)?;
        Ok(TimeAid {
            unix_time_ms: self.unix_time_ms,
            observed_at_us: received_us,
            uncertainty,
            max_age,
            drift_ppm,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bound_contains_causal_endpoints_and_asymmetric_exchange_delays() {
        let request_utc_ms = 1_800_000_000_000;
        let receipt_utc_ms = request_utc_ms + 1_000;
        // The peer may sample anywhere in the exchange, and its clock can err
        // in either direction. No network-delay symmetry is assumed.
        for sample_after_ms in [0, 1, 500, 999, 1_000] {
            for source_error_ms in [-2, 0, 2] {
                let sample = TimeSample {
                    unix_time_ms: request_utc_ms + sample_after_ms + source_error_ms,
                    uncertainty: Duration::from_millis(2),
                };
                let aid = sample
                    .into_aid(5_000_000, 6_000_000, 1, Duration::from_secs(60), 0)
                    .unwrap();
                let error = Duration::from_millis(receipt_utc_ms.abs_diff(aid.unix_time_ms));
                assert!(error <= aid.uncertainty);
                assert_eq!(aid.unix_time_ms, sample.unix_time_ms);
                assert_eq!(aid.observed_at_us, 6_000_000);
            }
        }
    }

    #[test]
    fn one_millisecond_clock_bound_covers_unobserved_tick_phase() {
        let sample = TimeSample {
            unix_time_ms: 1_800_000_000_000,
            uncertainty: Duration::ZERO,
        };
        // The peer samples at request time. These are actual elapsed-time
        // endpoints; only the device observations are floored to 1 ms ticks.
        for (request_us, receipt_us) in [(0, 999), (999, 1_000), (1, 1_999), (999, 2_001)] {
            let aid = sample
                .into_aid(
                    request_us / 1_000 * 1_000,
                    receipt_us / 1_000 * 1_000,
                    1_000,
                    Duration::from_secs(1),
                    0,
                )
                .unwrap();
            let actual_error = Duration::from_micros(receipt_us - request_us);
            assert!(actual_error <= aid.uncertainty);
        }
    }

    #[test]
    fn timestamp_and_drift_fractions_round_outward() {
        let sample = TimeSample {
            unix_time_ms: 1_800_000_000_000,
            uncertainty: Duration::from_nanos(23),
        };
        // A measured 1 us exchange can actually last almost 2 us. Drift is
        // also rounded outward, including immediately above an exact boundary.
        for (drift_ppm, expected_ns) in [
            (0, 2_023),
            (1, 3_023),
            (499_999, 3_023),
            (500_000, 3_023),
            (500_001, 4_023),
        ] {
            let aid = sample
                .into_aid(10, 11, 1, Duration::from_secs(1), drift_ppm)
                .unwrap();
            assert_eq!(aid.uncertainty, Duration::from_nanos(expected_ns));
        }
        let aid = sample
            .into_aid(10, 10, 1, Duration::from_secs(1), 0)
            .unwrap();
        assert_eq!(aid.uncertainty, Duration::from_nanos(1_023));
    }

    #[test]
    fn original_receipt_stamp_controls_holdover_and_expiry() {
        let sample = TimeSample {
            unix_time_ms: 1_800_000_000_000,
            uncertainty: Duration::from_millis(7),
        };
        let aid = sample
            .into_aid(999_000, 1_000_000, 1, Duration::from_secs(1), 20)
            .unwrap();
        assert_eq!(aid.uncertainty, Duration::from_micros(8_002));
        assert_eq!(
            aid.at(1_000_000),
            Ok((sample.unix_time_ms, aid.uncertainty))
        );
        assert_eq!(
            aid.at(2_000_000),
            Ok((sample.unix_time_ms + 1_000, Duration::from_micros(8_022)))
        );
        assert_eq!(aid.at(2_000_001), Err(SubmitError::Expired));
        assert_eq!(aid.observed_at_us, 1_000_000);
    }

    #[test]
    fn reversed_timestamps_zero_age_and_arithmetic_overflow_are_rejected() {
        let sample = TimeSample {
            unix_time_ms: 0,
            uncertainty: Duration::ZERO,
        };
        let age = Duration::from_secs(1);
        for (start, receipt, max_age, drift_ppm) in [
            (2, 1, age, 0),
            (0, 1, Duration::ZERO, 0),
            (0, u64::MAX, age, 0),
            (0, u64::MAX - 1, age, 2),
            (0, u64::MAX - 1, age, 1),
        ] {
            assert_eq!(
                sample.into_aid(start, receipt, 1, max_age, drift_ppm),
                Err(SubmitError::InvalidInput)
            );
        }
        assert_eq!(
            TimeSample {
                uncertainty: Duration::MAX,
                ..sample
            }
            .into_aid(0, 0, 1, age, 0),
            Err(SubmitError::InvalidInput)
        );
        let aid = TimeSample {
            uncertainty: Duration::MAX - Duration::from_micros(1),
            ..sample
        }
        .into_aid(0, 0, 1, age, 0)
        .unwrap();
        assert_eq!(aid.uncertainty, Duration::MAX);
    }
}
