//! Tracker upload admission on the existing gateway HTTPS control route.
use crate::{bearer, config::Tracker, Failure};
use axum::{
    body::Bytes,
    extract::{Path, State},
    http::{HeaderMap, StatusCode},
    response::IntoResponse,
};
use nxrs_gateway_telemetry::{
    metrics::Metrics,
    production::{decompress, journal_id, Archive, MAX_UPLOAD_BYTES},
};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, HashSet},
    sync::{Arc, Mutex},
};
use subtle::ConstantTimeEq;
use tokio::sync::Semaphore;

#[derive(Clone, Default)]
pub(crate) struct Trackers(Arc<BTreeMap<String, Device>>);

// Keep at most one production filesystem operation admitted across devices.
static PRODUCTION_IO: Semaphore = Semaphore::const_new(1);

struct Device {
    credential: String,
    archive: Arc<Mutex<Archive>>,
    metrics: Arc<Metrics>,
}

impl Trackers {
    pub(crate) fn open(config: &[Tracker]) -> Result<Self, &'static str> {
        let mut devices = BTreeMap::new();
        for tracker in config {
            let metrics = Arc::new(Metrics::default());
            let archive = Archive::open(
                &tracker.archive_directory,
                tracker.max_archive_bytes,
                metrics.clone(),
            )
            .map_err(|_| "cannot open tracker archive")?;
            devices.insert(
                tracker.tracker_id.clone(),
                Device {
                    credential: tracker.token_sha256.clone(),
                    archive: Arc::new(Mutex::new(archive)),
                    metrics,
                },
            );
        }
        Ok(Self(Arc::new(devices)))
    }

    // The existing control scrape already has a private loopback listener.
    // Merge fixed metric names and attach only validated configured device IDs.
    pub(crate) fn metrics(&self) -> String {
        let mut output = String::new();
        let mut seen = HashSet::new();
        for (id, device) in self.0.iter() {
            for line in device.metrics.snapshot().lines() {
                if line.starts_with("# TYPE ") {
                    if seen.insert(line.to_owned()) {
                        output.push_str(line);
                        output.push('\n');
                    }
                } else if let Some((metric, value)) = line.split_once(' ') {
                    if let Some(labels) = metric.strip_suffix('}') {
                        output.push_str(&format!("{labels},device=\"{id}\"}} {value}\n"));
                    } else {
                        output.push_str(&format!("{metric}{{device=\"{id}\"}} {value}\n"));
                    }
                }
            }
        }
        output
    }
}

pub(crate) async fn upload(
    State(trackers): State<Trackers>,
    Path(id): Path<String>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<impl IntoResponse, Failure> {
    let token = bearer(&headers)?;
    let device = trackers
        .0
        .get(&id)
        .ok_or(Failure(StatusCode::UNAUTHORIZED))?;
    let hash = format!("{:x}", Sha256::digest(token.as_bytes()));
    if !bool::from(hash.as_bytes().ct_eq(device.credential.as_bytes())) {
        return Err(Failure(StatusCode::UNAUTHORIZED));
    }
    let journal = headers
        .get("x-nxrs-journal")
        .and_then(|v| v.to_str().ok())
        .filter(|id| journal_id(id))
        .ok_or(Failure(StatusCode::BAD_REQUEST))?;
    if headers.get_all("x-nxrs-journal").iter().count() != 1
        || headers.get_all("x-nxrs-compression").iter().count() > 1
        || body.is_empty()
        || body.len() > MAX_UPLOAD_BYTES
    {
        return Err(Failure(StatusCode::BAD_REQUEST));
    }
    let deflate = match headers.get("x-nxrs-compression").map(|v| v.to_str()) {
        None => false,
        Some(Ok("deflate")) => true,
        _ => return Err(Failure(StatusCode::BAD_REQUEST)),
    };
    let permit = PRODUCTION_IO
        .try_acquire()
        .map_err(|_| Failure(StatusCode::TOO_MANY_REQUESTS))?;
    let archive = device.archive.clone();
    let metrics = device.metrics.clone();
    let journal = journal.to_owned();
    // Permit remains owned by the blocking task until synchronization finishes.
    // A cancelled HTTP request cannot release an in-flight archive admission.
    let receipt = tokio::task::spawn_blocking(move || {
        let _permit = permit;
        let result = decompress(&body, deflate).and_then(|batch| {
            archive
                .lock()
                .map_err(|_| std::io::ErrorKind::Other)?
                .accept(&journal, &batch)
        });
        if result.is_err() {
            metrics.reject_production();
        }
        result
    })
    .await
    .map_err(|_| Failure(StatusCode::SERVICE_UNAVAILABLE))?
    .map_err(|err| {
        Failure(match err.kind() {
            std::io::ErrorKind::InvalidData | std::io::ErrorKind::InvalidInput => {
                StatusCode::BAD_REQUEST
            }
            std::io::ErrorKind::AlreadyExists => StatusCode::CONFLICT,
            _ => StatusCode::SERVICE_UNAVAILABLE,
        })
    })?;
    Ok((
        [(axum::http::header::CONTENT_TYPE, "application/octet-stream")],
        receipt.to_vec(),
    ))
}
