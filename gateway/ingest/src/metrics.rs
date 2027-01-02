//! Per-source counters, shared only with the optional private scrape endpoint.
use nxrs_gateway_metrics::{metric, unix_seconds, Latency};
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

#[derive(Default)]
pub struct Metrics {
    pub(crate) frames: AtomicU64,
    pub(crate) bytes: AtomicU64,
    pub(crate) gaps: AtomicU64,
    pub(crate) encoded: AtomicU64,
    pub(crate) attempts: AtomicU64,
    pub(crate) failures: AtomicU64,
    pub(crate) stale: AtomicU64,
    pub(crate) detections: AtomicU64,
    pub(crate) last_frame: AtomicU64,
    pub(crate) last_detection: AtomicU64,
    pub(crate) backlog_ms: AtomicU64,
    pub(crate) admission: Latency,
    pub(crate) inference: Latency,
}
impl Metrics {
    pub fn snapshot(&self) -> String {
        let mut output = String::with_capacity(1024);
        for (name, counter) in [
            ("nxrs_camera_frames_total", &self.frames),
            ("nxrs_camera_bytes_total", &self.bytes),
            ("nxrs_camera_sequence_gaps_total", &self.gaps),
            ("nxrs_camera_encoded_frames_total", &self.encoded),
            ("nxrs_camera_connection_attempts_total", &self.attempts),
            ("nxrs_camera_connection_failures_total", &self.failures),
            ("nxrs_camera_stale_failures_total", &self.stale),
            ("nxrs_camera_detection_observations_total", &self.detections),
        ] {
            metric(&mut output, name, "counter", counter.load(Relaxed));
        }
        for (name, gauge) in [
            ("nxrs_camera_last_frame_timestamp_seconds", &self.last_frame),
            (
                "nxrs_camera_last_detection_timestamp_seconds",
                &self.last_detection,
            ),
        ] {
            metric(&mut output, name, "gauge", gauge.load(Relaxed));
        }
        metric(
            &mut output,
            "nxrs_camera_additional_backlog_seconds",
            "gauge",
            self.backlog_ms.load(Relaxed) as f64 / 1000.0,
        );
        self.admission
            .write(&mut output, "nxrs_camera_admission_duration_seconds");
        self.inference
            .write(&mut output, "nxrs_camera_inference_duration_seconds");
        output
    }

    pub(crate) fn frame(&self, bytes: usize, gap: u64) {
        self.frames.fetch_add(1, Relaxed);
        self.bytes.fetch_add(bytes as u64, Relaxed);
        self.gaps.fetch_add(gap, Relaxed);
        self.last_frame.store(unix_seconds(), Relaxed);
    }
    pub(crate) fn detection(&self, inference_us: u64) {
        self.inference.observe_us(inference_us);
        self.detections.fetch_add(1, Relaxed);
        self.last_detection.store(unix_seconds(), Relaxed);
    }
}
