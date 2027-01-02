//! Small, host-only Prometheus endpoint. Producers update their own counters;
//! scraping formats snapshots on the gateway's existing async runtime.
#![forbid(unsafe_code)]
use axum::{http::header, routing::get, Router};
use std::{
    fmt::Write,
    io,
    net::{Ipv4Addr, TcpListener},
    time::SystemTime,
};

pub const CONTENT_TYPE: &str = "text/plain; version=0.0.4; charset=utf-8";

pub fn bind(port: u16) -> io::Result<TcpListener> {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, port))?;
    listener.set_nonblocking(true)?;
    Ok(listener)
}

/// Monitoring startup has its own failure boundary. The data plane continues
/// if the optional port is unavailable; the normal process journal records why.
pub fn bind_optional(port: Option<u16>) -> Option<TcpListener> {
    port.and_then(|port| match bind(port) {
        Ok(listener) => Some(listener),
        Err(error) => {
            eprintln!(
                "nxrs-gateway: metrics port {port} unavailable: {:?}",
                error.kind()
            );
            None
        }
    })
}

/// A private endpoint with a fixed set of metrics. The caller owns shutdown.
pub async fn serve(
    listener: TcpListener,
    snapshot: impl Fn() -> String + Clone + Send + Sync + 'static,
) -> io::Result<()> {
    if !listener.local_addr()?.ip().is_loopback() {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let listener = tokio::net::TcpListener::from_std(listener)?;
    let router = Router::new().route(
        "/metrics",
        get(move || {
            let snapshot = snapshot.clone();
            async move { ([(header::CONTENT_TYPE, CONTENT_TYPE)], snapshot()) }
        }),
    );
    axum::serve(listener, router).await
}

/// Emit one metric with a static name and type. Callers own the metric contract.
pub fn metric(out: &mut String, name: &str, kind: &str, value: impl std::fmt::Display) {
    writeln!(out, "# TYPE {name} {kind}\n{name} {value}").expect("String write");
}

pub fn unix_seconds() -> u64 {
    SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .map_or(0, |time| time.as_secs())
}

/// Fixed latency buckets shared by gateway owners. Only one bucket and the
/// sum are updated per observation. Cumulative buckets are built at scrape time.
#[derive(Default)]
pub struct Latency {
    buckets: [std::sync::atomic::AtomicU64; 9],
    sum_us: std::sync::atomic::AtomicU64,
}
impl Latency {
    const LIMITS_US: [u64; 8] = [
        1_000, 5_000, 10_000, 25_000, 50_000, 100_000, 500_000, 2_000_000,
    ];

    pub fn observe_us(&self, elapsed_us: u64) {
        use std::sync::atomic::Ordering::Relaxed;
        let bucket = Self::LIMITS_US.partition_point(|limit| *limit < elapsed_us);
        self.buckets[bucket].fetch_add(1, Relaxed);
        self.sum_us.fetch_add(elapsed_us, Relaxed);
    }

    pub fn observe(&self, elapsed: std::time::Duration) {
        self.observe_us(elapsed.as_micros().min(u64::MAX as u128) as u64);
    }

    pub fn write(&self, out: &mut String, name: &str) {
        use std::sync::atomic::Ordering::Relaxed;
        writeln!(out, "# TYPE {name} histogram").unwrap();
        let mut count = 0;
        for (limit, bucket) in Self::LIMITS_US.into_iter().zip(&self.buckets) {
            count += bucket.load(Relaxed);
            writeln!(
                out,
                "{name}_bucket{{le=\"{}\"}} {count}",
                limit as f64 / 1_000_000.0
            )
            .unwrap();
        }
        count += self.buckets[8].load(Relaxed);
        writeln!(
            out,
            "{name}_bucket{{le=\"+Inf\"}} {count}\n{name}_count {count}\n{name}_sum {}",
            self.sum_us.load(Relaxed) as f64 / 1_000_000.0
        )
        .unwrap();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn occupied_optional_metrics_port_is_unavailable() {
        let listener = bind(0).unwrap();
        assert!(bind_optional(Some(listener.local_addr().unwrap().port())).is_none());
    }

    #[test]
    fn latency_buckets_are_cumulative_and_include_overflow() {
        let latency = Latency::default();
        for sample in [1000, 10_000, 3_000_000] {
            latency.observe_us(sample);
        }
        let mut output = String::new();
        latency.write(&mut output, "test_duration_seconds");
        assert!(output.contains("test_duration_seconds_bucket{le=\"0.001\"} 1\n"));
        assert!(output.contains("test_duration_seconds_bucket{le=\"0.01\"} 2\n"));
        assert!(output.contains("test_duration_seconds_bucket{le=\"+Inf\"} 3\n"));
        assert!(output.contains("test_duration_seconds_sum 3.011\n"));
    }
}
