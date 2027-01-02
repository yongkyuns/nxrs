//! Observes admitted records using the capability-owned Protobuf schema.
//! Sampling metrics never change archive admission or acknowledgements.
use micropb::{MessageDecode, PbDecoder};
use nxrs_gateway_metrics::{metric, unix_seconds, Latency};
use std::sync::{
    atomic::{AtomicU64, Ordering::Relaxed},
    Arc, Mutex,
};
use telemetry::logs::{Kind, Record};

#[rustfmt::skip]
#[allow(dead_code, non_snake_case, non_camel_case_types, unused_parens, unused_variables, unused_imports, clippy::all)]
mod sensor { include!(concat!(env!("OUT_DIR"), "/sensor.rs")); }
#[rustfmt::skip]
#[allow(dead_code, non_snake_case, non_camel_case_types, unused_parens, unused_variables, unused_imports, clippy::all)]
mod capture { include!(concat!(env!("OUT_DIR"), "/capture_info.rs")); }
#[rustfmt::skip]
#[allow(dead_code, non_snake_case, non_camel_case_types, unused_parens, unused_variables, unused_imports, clippy::all)]
mod position { include!(concat!(env!("OUT_DIR"), "/position.rs")); }
#[rustfmt::skip]
#[allow(dead_code, non_snake_case, non_camel_case_types, unused_parens, unused_variables, unused_imports, clippy::all)]
mod logging { include!(concat!(env!("OUT_DIR"), "/log.rs")); }
use capture::nxrs_::telemetry_::v1_::CaptureInfo;
use logging::nxrs_::logging_::v1_::LogChunk;
use position::nxrs_::telemetry_::v1_::{PositionBatch, PositionFix};
use sensor::nxrs_::telemetry_::v1_::SensorBatch;

#[derive(Default)]
pub struct Metrics {
    protobuf: AtomicU64,
    syslog: AtomicU64,
    syslog_bytes: AtomicU64,
    bytes: AtomicU64,
    discontinuities: AtomicU64,
    decode_errors: AtomicU64,
    overflow: AtomicU64,
    samples: [AtomicU64; 3],
    missed: [AtomicU64; 3],
    reordered: [AtomicU64; 3],
    rates: [AtomicU64; 3],
    last_samples: [AtomicU64; 3],
    last_record: AtomicU64,
    positions: AtomicU64,
    last_position: Mutex<Option<PositionFix>>,
    production_stored_bytes: AtomicU64,
    production_batches: AtomicU64,
    production_byte_limit: AtomicU64,
    production_batch_limit: AtomicU64,
    production_rejected: AtomicU64,
    production_replays: AtomicU64,
    production_log_gaps: AtomicU64,
    durable_write: Latency,
}
const SOURCES: [&str; 3] = ["imu1", "imu2", "gnss"];
impl Metrics {
    pub fn set_production_limits(&self, bytes: u64, batches: u64) {
        self.production_byte_limit.store(bytes, Relaxed);
        self.production_batch_limit.store(batches, Relaxed);
    }
    pub fn set_production_storage(&self, bytes: u64, batches: u64) {
        self.production_stored_bytes.store(bytes, Relaxed);
        self.production_batches.store(batches, Relaxed);
    }
    pub fn reject_production(&self) {
        self.production_rejected.fetch_add(1, Relaxed);
    }
    pub fn production_replay(&self) {
        self.production_replays.fetch_add(1, Relaxed);
    }
    pub fn production_gap(&self) {
        self.discontinuities.fetch_add(1, Relaxed);
    }
    pub fn production_log_gap(&self) {
        self.production_log_gaps.fetch_add(1, Relaxed);
    }
    pub fn snapshot(&self) -> String {
        use std::fmt::Write;
        let mut out = String::with_capacity(2048);
        for (name, counter) in [
            ("nxrs_telemetry_protobuf_records_total", &self.protobuf),
            ("nxrs_telemetry_syslog_chunks_total", &self.syslog),
            ("nxrs_telemetry_syslog_bytes_total", &self.syslog_bytes),
            ("nxrs_telemetry_archive_bytes_total", &self.bytes),
            (
                "nxrs_telemetry_sequence_discontinuities_total",
                &self.discontinuities,
            ),
            (
                "nxrs_telemetry_observation_decode_errors_total",
                &self.decode_errors,
            ),
            ("nxrs_tracker_export_overflows_total", &self.overflow),
            ("nxrs_tracker_positions_total", &self.positions),
            (
                "nxrs_tracker_rejected_uploads_total",
                &self.production_rejected,
            ),
            (
                "nxrs_tracker_replayed_uploads_total",
                &self.production_replays,
            ),
            (
                "nxrs_tracker_syslog_discontinuities_total",
                &self.production_log_gaps,
            ),
        ] {
            metric(&mut out, name, "counter", counter.load(Relaxed));
        }
        metric(
            &mut out,
            "nxrs_telemetry_last_record_timestamp_seconds",
            "gauge",
            self.last_record.load(Relaxed),
        );
        for (name, kind, values, scale) in [
            ("nxrs_tracker_samples_total", "counter", &self.samples, 1.0),
            (
                "nxrs_tracker_missed_samples_total",
                "counter",
                &self.missed,
                1.0,
            ),
            (
                "nxrs_tracker_reordered_samples_total",
                "counter",
                &self.reordered,
                1.0,
            ),
            (
                "nxrs_tracker_requested_rate_hertz",
                "gauge",
                &self.rates,
                1000.0,
            ),
            (
                "nxrs_tracker_last_sample_timestamp_seconds",
                "gauge",
                &self.last_samples,
                1.0,
            ),
        ] {
            writeln!(out, "# TYPE {name} {kind}").unwrap();
            for (source, value) in SOURCES.into_iter().zip(values) {
                writeln!(
                    out,
                    "{name}{{source=\"{source}\"}} {}",
                    value.load(Relaxed) as f64 / scale
                )
                .unwrap();
            }
        }
        metric(
            &mut out,
            "nxrs_tracker_archive_stored_bytes",
            "gauge",
            self.production_stored_bytes.load(Relaxed),
        );
        metric(
            &mut out,
            "nxrs_tracker_archive_batches",
            "gauge",
            self.production_batches.load(Relaxed),
        );
        metric(
            &mut out,
            "nxrs_tracker_archive_byte_limit",
            "gauge",
            self.production_byte_limit.load(Relaxed),
        );
        metric(
            &mut out,
            "nxrs_tracker_archive_batch_limit",
            "gauge",
            self.production_batch_limit.load(Relaxed),
        );
        let position = *self.last_position.lock().unwrap();
        let observed = position.and_then(|fix| fix.observed_unix_ms).unwrap_or(0);
        metric(
            &mut out,
            "nxrs_tracker_position_timestamp_seconds",
            "gauge",
            observed as f64 / 1000.0,
        );
        if let Some(fix) = position {
            metric(
                &mut out,
                "nxrs_tracker_latitude_degrees",
                "gauge",
                fix.latitude_e7.unwrap() as f64 / 1e7,
            );
            metric(
                &mut out,
                "nxrs_tracker_longitude_degrees",
                "gauge",
                fix.longitude_e7.unwrap() as f64 / 1e7,
            );
            metric(
                &mut out,
                "nxrs_tracker_position_source",
                "gauge",
                fix.source.unwrap(),
            );
            if let Some(speed) = fix.speed_mmps {
                metric(
                    &mut out,
                    "nxrs_tracker_speed_meters_per_second",
                    "gauge",
                    speed as f64 / 1000.0,
                );
            }
            if let Some(heading) = fix.heading_deg {
                metric(&mut out, "nxrs_tracker_heading_degrees", "gauge", heading);
            }
        }
        self.durable_write
            .write(&mut out, "nxrs_telemetry_durable_write_duration_seconds");
        out
    }
}

fn position_batch(payload: &[u8]) -> Option<PositionBatch> {
    let mut batch = PositionBatch::default();
    batch
        .decode(&mut PbDecoder::new(payload), payload.len())
        .ok()?;
    if batch.fixes.is_empty()
        || batch.fixes.iter().any(|fix| {
            !fix.observed_unix_ms.is_some_and(|ms| ms != 0)
                || !fix
                    .latitude_e7
                    .is_some_and(|lat| (-900_000_000..=900_000_000).contains(&lat))
                || !fix
                    .longitude_e7
                    .is_some_and(|lon| (-1_800_000_000..=1_800_000_000).contains(&lon))
                || !fix.source.is_some_and(|source| (1..=3).contains(&source))
                || fix.heading_deg.is_some_and(|heading| heading >= 360)
                || fix.speed_mmps.is_some_and(|speed| speed > 200_000)
        })
    {
        return None;
    }
    Some(batch)
}

fn log_chunk(payload: &[u8]) -> Option<LogChunk> {
    let mut log = LogChunk::default();
    log.decode(&mut PbDecoder::new(payload), payload.len())
        .ok()?;
    (log.sequence.is_some()
        && log
            .data
            .as_ref()
            .is_some_and(|bytes| (1..=96).contains(&bytes.len())))
    .then_some(log)
}

pub(crate) fn production_log_sequence(record: &Record<'_>) -> Option<u64> {
    if record.schema != "nxrs.logging.v1.LogChunk" {
        return None;
    }
    log_chunk(record.payload)?.sequence
}

pub(crate) fn production_record(record: &Record<'_>) -> bool {
    match (record.kind, record.schema) {
        (Kind::Protobuf, "nxrs.telemetry.v1.PositionBatch") => {
            position_batch(record.payload).is_some()
        }
        (Kind::Protobuf, "nxrs.logging.v1.LogChunk") => log_chunk(record.payload).is_some(),
        _ => false,
    }
}

/// Owned by one admitted stream, with only one writer. Consecutive sequence
/// tracking restarts at a capture boundary; replayed or reversed samples are
/// counted separately from forward gaps.
pub struct Observer {
    metrics: Arc<Metrics>,
    next_record: Option<u64>,
    next_unique: Option<u64>,
    last: [Option<u32>; 3],
}
impl Observer {
    pub fn new(metrics: Arc<Metrics>) -> Self {
        Self {
            metrics,
            next_record: None,
            next_unique: None,
            last: [None; 3],
        }
    }

    pub(crate) fn durable_write(&self, elapsed: std::time::Duration) {
        self.metrics.durable_write.observe(elapsed);
    }

    pub(crate) fn record(&mut self, record: &Record<'_>, length: usize) {
        let now = unix_seconds();
        self.metrics.bytes.fetch_add(length as u64, Relaxed);
        self.metrics.last_record.store(now, Relaxed);
        if self
            .next_record
            .is_some_and(|expected| expected != record.sequence)
        {
            self.metrics.discontinuities.fetch_add(1, Relaxed);
        }
        self.next_record = Some(record.sequence.wrapping_add(1));
        let replayed = self
            .next_unique
            .is_some_and(|expected| record.sequence < expected);
        if !replayed {
            self.next_unique = self.next_record;
        }
        match record.kind {
            Kind::Syslog => {
                self.metrics.syslog.fetch_add(1, Relaxed);
                self.metrics
                    .syslog_bytes
                    .fetch_add(record.payload.len() as u64, Relaxed);
            }
            Kind::Protobuf => {
                self.metrics.protobuf.fetch_add(1, Relaxed);
                if replayed {
                    return;
                }
                let valid = match record.schema {
                    "nxrs.telemetry.v1.CaptureInfo" => self.capture(record.payload),
                    "nxrs.telemetry.v1.SensorBatch" => self.batch(record.payload, now),
                    "nxrs.telemetry.v1.PositionBatch" => self.positions(record.payload),
                    "nxrs.logging.v1.LogChunk" => self.syslog(record.payload),
                    _ => true,
                };
                if !valid {
                    self.metrics.decode_errors.fetch_add(1, Relaxed);
                }
            }
        }
    }

    fn positions(&mut self, payload: &[u8]) -> bool {
        let Some(batch) = position_batch(payload) else {
            return false;
        };
        self.metrics
            .positions
            .fetch_add(batch.fixes.len() as u64, Relaxed);
        let mut latest = self.metrics.last_position.lock().unwrap();
        for fix in batch.fixes {
            if latest.is_none_or(|known| fix.observed_unix_ms > known.observed_unix_ms) {
                *latest = Some(fix);
            }
        }
        true
    }

    fn syslog(&mut self, payload: &[u8]) -> bool {
        let Some(log) = log_chunk(payload) else {
            return false;
        };
        self.metrics.syslog.fetch_add(1, Relaxed);
        self.metrics
            .syslog_bytes
            .fetch_add(log.data.as_ref().unwrap().len() as u64, Relaxed);
        true
    }

    fn capture(&mut self, payload: &[u8]) -> bool {
        let mut info = CaptureInfo::default();
        if info
            .decode(&mut PbDecoder::new(payload), payload.len())
            .is_err()
        {
            return false;
        }
        let Some(gnss) = info.gnss_rate_millihertz else {
            return false;
        };
        let mut rates = [0, 0, gnss];
        let mut seen = [false; 2];
        for imu in &info.imu {
            let (Some(source @ 1..=2), Some(rate)) = (imu.source, imu.rate_millihertz) else {
                return false;
            };
            let index = source as usize - 1;
            if std::mem::replace(&mut seen[index], true) {
                return false;
            }
            rates[index] = rate;
        }
        self.last = [None; 3];
        for gauge in &self.metrics.last_samples {
            gauge.store(0, Relaxed);
        }
        for (gauge, rate) in self.metrics.rates.iter().zip(rates) {
            gauge.store(rate as u64, Relaxed);
        }
        true
    }

    fn batch(&mut self, payload: &[u8], now: u64) -> bool {
        let mut batch = SensorBatch::default();
        if batch
            .decode(&mut PbDecoder::new(payload), payload.len())
            .is_err()
        {
            return false;
        }
        for block in batch.imu1.iter().chain(batch.imu2.iter()) {
            let samples = 1 + block.elapsed_ms.len();
            let mask = block.float_mask.unwrap_or(0);
            let floats = mask.count_ones() as usize;
            if mask >> samples != 0
                || block.values.len() != 6 * floats
                || block.counts.len() != 6 * (samples - floats)
            {
                return false;
            }
            if block.first_sequence.is_none()
                || block.first_time_ms.is_none()
                || (!block.sequence_deltas.is_empty()
                    && block.sequence_deltas.len() != block.elapsed_ms.len())
                || block.sequence_deltas.contains(&0)
            {
                return false;
            }
        }
        if batch.gnss.iter().any(|fix| {
            fix.sequence.is_none()
                || fix.time_ms.is_none()
                || fix.latitude_deg.is_none()
                || fix.longitude_deg.is_none()
                || fix.speed_mps.is_none()
        }) || batch
            .overflow
            .as_ref()
            .is_some_and(|overflow| overflow.source.is_none() || overflow.sequence.is_none())
        {
            return false;
        }
        for (index, blocks) in [&batch.imu1, &batch.imu2].into_iter().enumerate() {
            for block in blocks {
                let mut sequence = block.first_sequence.unwrap();
                self.sample(index, sequence, now);
                for i in 0..block.elapsed_ms.len() {
                    sequence =
                        sequence.wrapping_add(block.sequence_deltas.get(i).copied().unwrap_or(1));
                    self.sample(index, sequence, now);
                }
            }
        }
        for fix in &batch.gnss {
            self.sample(2, fix.sequence.unwrap(), now);
        }
        if batch.overflow.is_some() {
            self.metrics.overflow.fetch_add(1, Relaxed);
        }
        true
    }
    fn sample(&mut self, source: usize, sequence: u32, now: u64) {
        if let Some(last) = self.last[source] {
            let delta = sequence.wrapping_sub(last);
            if delta == 0 || delta >= 1 << 31 {
                self.metrics.reordered[source].fetch_add(1, Relaxed);
                return;
            }
            self.metrics.missed[source].fetch_add((delta - 1) as u64, Relaxed);
        }
        self.last[source] = Some(sequence);
        self.metrics.samples[source].fetch_add(1, Relaxed);
        self.metrics.last_samples[source].store(now, Relaxed);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Instant;
    use telemetry::logs::Stream;

    #[test]
    fn observes_real_schema_and_keeps_raw_archive_unchanged() {
        let fixture: serde_json::Value = serde_json::from_str(include_str!(
            "../../../service/navigation/proto/sensor-batch-fixture.json"
        ))
        .unwrap();
        let now = Instant::now();
        let mut stream = Stream::<512>::default();
        let mut wire = Vec::new();
        for name in ["batch", "overflow", "bad"] {
            let hex = fixture[name].as_str().unwrap();
            let payload: Vec<u8> = (8..hex.len())
                .step_by(2)
                .map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap())
                .collect();
            assert!(stream
                .offer_proto(now, "nxrs.telemetry.v1.SensorBatch", |out| {
                    out[..payload.len()].copy_from_slice(&payload);
                    Ok(Some(payload.len()))
                })
                .unwrap());
            stream.service(&mut wire, now).unwrap();
        }
        assert!(stream
            .offer_syslog(now, |out| {
                out[..2].copy_from_slice(b"ok");
                Ok(2)
            })
            .unwrap());
        stream.service(&mut wire, now).unwrap();
        let metrics = Arc::new(Metrics::default());
        let mut observer = Observer::new(metrics.clone());
        let mut archive = Vec::new();
        let received = crate::ingest_observed(
            wire.as_slice(),
            &mut archive,
            wire.len() as u64,
            Some(&mut observer),
        )
        .unwrap();
        assert_eq!(wire, archive);
        assert_eq!((received.protobuf, received.syslog), (3, 1));
        assert_eq!(
            metrics.samples.each_ref().map(|v| v.load(Relaxed)),
            [2, 1, 1]
        );
        assert_eq!(
            metrics.missed.each_ref().map(|v| v.load(Relaxed)),
            [1, 0, 0]
        );
        assert_eq!(metrics.overflow.load(Relaxed), 1);
        assert_eq!(metrics.decode_errors.load(Relaxed), 1);
        assert_eq!(metrics.syslog_bytes.load(Relaxed), 2);
        assert!(metrics
            .snapshot()
            .contains("nxrs_tracker_samples_total{source=\"imu1\"} 2"));
        // A retry appends the same bytes, but does not count the sensor data twice.
        let mut replay = Vec::new();
        crate::ingest_observed(
            wire.as_slice(),
            &mut replay,
            wire.len() as u64,
            Some(&mut observer),
        )
        .unwrap();
        assert_eq!(replay, wire);
        assert_eq!(
            metrics.samples.each_ref().map(|v| v.load(Relaxed)),
            [2, 1, 1]
        );
        assert_eq!(metrics.discontinuities.load(Relaxed), 1);
        assert_eq!(metrics.syslog.load(Relaxed), 2);
    }
}
