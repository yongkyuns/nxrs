//! Durable identity denial and bounded ownership of WebRTC and RTSP readers.
use crate::{config::{self, Config}, policy::{MediaAuth, Policy}, revocations::{private_read, Store}};
use axum::http::StatusCode;
use serde::Deserialize;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{collections::{HashMap, HashSet}, net::{IpAddr, SocketAddr}, path::{Path, PathBuf}, sync::Arc, time::{Duration, Instant}};
use subtle::ConstantTimeEq;
use tokio::sync::Mutex;

pub const MAX_SESSIONS: usize = 256;
const MAX_PER_VIEWER: usize = 4;
const HEALTH_WINDOW: Duration = Duration::from_secs(5);

#[derive(Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Settings {
    pub revocations_file: PathBuf,
    pub media_api: SocketAddr,
    pub media_api_token: String,
}
impl Settings {
    pub fn read(path: &Path) -> Result<Self, &'static str> {
        serde_json::from_slice(&private_read(path, 16_384)?).map_err(|_| "invalid security settings")
    }
    fn validate(&self, config: &Config) -> Result<(), &'static str> {
        let token_hash = hash_hex(&self.media_api_token);
        if !self.media_api.ip().is_loopback() || self.media_api.port() == 0
            || self.media_api == config.listen || self.media_api == config.auth_listen
            || !config::hex_token(&self.media_api_token) || !self.revocations_file.is_absolute()
            || config.viewers.iter().any(|v| v.token_sha256 == token_hash)
            || config.publishers.iter().any(|p| p.token_sha256 == token_hash) {
            return Err("invalid or reused media-management credentials/address");
        }
        Ok(())
    }
}
fn hash_hex(token: &str) -> String {
    Sha256::digest(token.as_bytes()).iter().map(|b| format!("{b:02x}")).collect()
}
pub fn session_id(id: &str) -> bool {
    id.len() == 36 && id.bytes().enumerate().all(|(i, b)| {
        if [8, 13, 18, 23].contains(&i) { b == b'-' }
        else { b.is_ascii_digit() || (b'a'..=b'f').contains(&b) }
    })
}

#[derive(Deserialize)]
pub struct Auth {
    #[serde(flatten)] pub request: MediaAuth,
    #[serde(default)] pub ip: String,
    #[serde(default)] pub id: Option<String>,
}
#[derive(Deserialize)]
pub struct RemoteSession {
    pub id: String,
    pub state: String,
    pub path: String,
    #[serde(rename = "peerConnectionEstablished")]
    pub established: bool,
}
struct Permit { viewer: String, expires: u64, deadline: Instant }
struct Session {
    viewer: String,
    path: String,
    admitted: Instant,
    invalid_mapping: bool,
}
#[derive(Clone, Copy, Eq, PartialEq)]
pub enum Transport { WebRtc, Rtsp }

#[derive(Default)]
struct Sessions {
    owned: HashMap<String, Session>,
    last_sync: Option<Instant>,
    bootstrapped: bool,
}
struct Enforcement {
    settings: Settings,
    store: Store,
    storage_failed: bool,
    permits: HashMap<String, Permit>,
    sessions: [Sessions; 2],
}
impl Enforcement {
    fn ready(&self, transport: Transport, now: Instant) -> bool {
        !self.storage_failed && self.sessions[transport as usize].last_sync.is_some_and(|at| now.saturating_duration_since(at) <= HEALTH_WINDOW)
    }
    fn prune(&mut self, wall: u64, now: Instant) {
        self.permits.retain(|_, permit| wall < permit.expires && now < permit.deadline);
    }
}

pub struct GatewayPolicy {
    inner: Policy,
    config: Config,
    enforcement: Option<Enforcement>,
    pub(crate) detections: crate::detections::Store,
    pub(crate) microphone: crate::microphone::Leases,
    recording_slots: HashMap<String, Arc<Mutex<()>>>,
}
impl GatewayPolicy {
    pub fn new(config: Config, settings: Option<Settings>) -> Result<Self, &'static str> {
        let mut inner = Policy::new(config.clone())?;
        let enforcement = if let Some(settings) = settings {
            settings.validate(&config)?;
            let store = Store::open(&settings.revocations_file)?;
            for id in &store.revoked {
                // Preserve old IDs in the store even if they have been removed from enrollment.
                if config.viewers.iter().any(|v| &v.viewer_id == id) {
                    inner.revoke(id).map_err(|_| "cannot restore revocation")?;
                }
            }
            Some(Enforcement { settings, store, storage_failed: false, permits: HashMap::new(),
                sessions: Default::default() })
        } else { None };
        let detections = crate::detections::Store::new(&config);
        let recording_slots = config.viewers.iter().filter(|viewer| viewer.scope == config::ViewerScope::RecordingControl)
            .map(|viewer| (viewer.camera_ids[0].clone(), Arc::new(Mutex::new(())))).collect();
        Ok(Self { inner, config, enforcement, detections, microphone: Default::default(), recording_slots })
    }
    /// Private operational status. Contains no credentials, detections or session IDs.
    pub fn monitoring_health(&mut self, now: Instant) -> Value {
        let (persistence, media, rtsp) = self.enforcement.as_ref().map_or(
            (None, false, false), |e| (Some(!e.storage_failed), e.ready(Transport::WebRtc, now), e.ready(Transport::Rtsp, now)));
        let devices: Vec<_> = self.config.cameras.iter().map(|camera| {
            let snapshot = self.detections.snapshot(&camera.camera_id, now, None);
            json!({"id": camera.camera_id,
                "detection_fresh": snapshot.source_online && snapshot.presence != person_detection::wire::Presence::Unavailable})
        }).collect();
        json!({"version": 1, "persistence_healthy": persistence, "media_control_ready": media,
            "rtsp_control_ready": rtsp, "cameras": devices})
    }
    pub fn catalog(&self, token: &str) -> Result<Value, StatusCode> {
        let catalog = self.inner.catalog(token)?;
        if self.enforcement.as_ref().is_some_and(|e| e.storage_failed) {
            return Err(StatusCode::SERVICE_UNAVAILABLE);
        }
        Ok(catalog)
    }
    pub(crate) fn detection_viewer(&self, token: &str, camera: &str) -> Result<&config::Viewer, StatusCode> {
        let viewer = self.inner.detection_viewer(token, camera)?;
        if self.enforcement.as_ref().is_some_and(|e| e.storage_failed) {
            return Err(StatusCode::SERVICE_UNAVAILABLE);
        }
        Ok(viewer)
    }
    pub(crate) fn source_mapping(&self, token: &str, site: &str, camera: &str) -> Result<Value, StatusCode> {
        let mapping = self.inner.source_mapping(token, site, camera)?;
        if !self.enforcement.as_ref().is_some_and(|e| e.ready(Transport::Rtsp, Instant::now())) {
            return Err(StatusCode::SERVICE_UNAVAILABLE);
        }
        Ok(mapping)
    }
    pub(crate) fn publisher_authorized(&self, token: &str, user: &str, camera: &str) -> bool {
        self.inner.publisher(token, user, camera)
    }
    pub(crate) fn microphone_controller(&self, token: &str, camera: &str) -> Result<(), StatusCode> {
        if self.enforcement.as_ref().is_some_and(|e| e.storage_failed) {
            return Err(StatusCode::SERVICE_UNAVAILABLE);
        }
        self.inner.microphone_controller(token, camera)
    }
    pub(crate) fn recording_target(&self, token: &str, camera: &str) -> Result<crate::recording::Target, StatusCode> {
        let device = self.inner.camera_controller(token, camera, config::ViewerScope::RecordingControl)?;
        let enforcement = self.enforcement.as_ref().filter(|e| !e.storage_failed)
            .ok_or(StatusCode::SERVICE_UNAVAILABLE)?;
        let slot = self.recording_slots.get(camera).ok_or(StatusCode::SERVICE_UNAVAILABLE)?;
        Ok(crate::recording::Target {
            path: device.stream_path.clone(),
            settings: enforcement.settings.clone(),
            slot: Arc::clone(slot),
        })
    }
    pub fn issue(&mut self, token: &str, camera: &str, wall: u64, now: Instant) -> Result<Value, StatusCode> {
        if let Some(e) = &mut self.enforcement {
            self.inner.catalog(token)?;
            e.prune(wall, now);
            if !e.ready(Transport::WebRtc, now) { return Err(StatusCode::SERVICE_UNAVAILABLE); }
            if e.permits.len() >= self.config.max_grants { return Err(StatusCode::TOO_MANY_REQUESTS); }
        }
        let grant = self.inner.issue(token, camera, wall, now)?;
        if let Some(e) = &mut self.enforcement {
            let token_hash = hash_hex(token);
            let viewer = self.config.viewers.iter().find(|v|
                bool::from(v.token_sha256.as_bytes().ct_eq(token_hash.as_bytes())))
                .ok_or(StatusCode::UNAUTHORIZED)?;
            let media_token = grant["access_token"].as_str().ok_or(StatusCode::SERVICE_UNAVAILABLE)?;
            e.permits.insert(hash_hex(media_token), Permit { viewer: viewer.viewer_id.clone(),
                expires: grant["expires_at"].as_u64().ok_or(StatusCode::SERVICE_UNAVAILABLE)?,
                deadline: now + Duration::from_secs(self.config.grant_ttl_seconds) });
        }
        Ok(grant)
    }
    pub fn authorize_media(&mut self, auth: &Auth, wall: u64, now: Instant) -> bool {
        let request = &auth.request;
        if let Some(e) = &self.enforcement {
            if request.action == "api" {
                // MediaMTX API permissions are coarse. Never send this privileged token to viewers.
                return request.user.is_empty() && request.password.is_empty() && request.path.is_empty()
                    && request.protocol.is_empty() && ["", "itemsPerPage=256"].contains(&request.query.as_str())
                    && config::hex_token(&request.token)
                    && bool::from(request.token.as_bytes().ct_eq(e.settings.media_api_token.as_bytes()));
            }
        }
        let transport = if request.protocol == "rtsp" && request.action == "read" {
            if !auth.ip.parse::<IpAddr>().is_ok_and(|ip| ip.is_loopback()) || !self.inner.camera_source(request) {
                return false;
            }
            Transport::Rtsp
        } else {
            if !self.inner.authorize_media(request, wall, now) { return false; }
            if request.action != "read" { return true; }
            Transport::WebRtc
        };
        let Some(e) = &mut self.enforcement else { return transport == Transport::WebRtc; };
        e.prune(wall, now);
        if !e.ready(transport, now) { return false; }
        let Some(id) = auth.id.as_deref().filter(|id| session_id(id)) else { return false; };
        let viewer = match transport {
            Transport::Rtsp => &request.user,
            Transport::WebRtc => match e.permits.get(&hash_hex(&request.token)) {
                Some(permit) => &permit.viewer,
                None => return false,
            },
        };
        let sessions = &mut e.sessions[transport as usize].owned;
        if let Some(existing) = sessions.get(id) {
            return !existing.invalid_mapping && existing.viewer == *viewer && existing.path == request.path;
        }
        if sessions.len() >= MAX_SESSIONS
            || sessions.values().filter(|s| s.viewer == *viewer).count() >= MAX_PER_VIEWER { return false; }
        sessions.insert(id.to_owned(), Session { viewer: viewer.clone(), path: request.path.clone(),
            admitted: now, invalid_mapping: false });
        true
    }
    /// The HTTP handler executes this on a blocking worker; cancellation cannot undo a denial.
    pub fn revoke(&mut self, viewer: &str) -> Result<StatusCode, StatusCode> {
        self.inner.revoke(viewer)?;
        if let Some(principal) = self.config.viewers.iter().find(|v| v.viewer_id == viewer) {
            match principal.scope {
                config::ViewerScope::MicrophoneControl => self.microphone.clear(&principal.camera_ids[0]),
                config::ViewerScope::RecordingControl => self.detections.set_analysis(
                    &principal.camera_ids[0], None, Instant::now(),
                ),
                _ => {},
            }
        }
        let Some(e) = &mut self.enforcement else { return Ok(StatusCode::NO_CONTENT); };
        e.permits.retain(|_, permit| permit.viewer != viewer);
        match e.store.revoke(viewer) {
            Ok(()) => { e.storage_failed = false; Ok(StatusCode::ACCEPTED) }
            Err(_) => { e.storage_failed = true; Err(StatusCode::SERVICE_UNAVAILABLE) }
        }
    }
    pub fn revocation_status(&self, viewer: &str, now: Instant) -> Result<Value, StatusCode> {
        let principal = self.config.viewers.iter().find(|v| v.viewer_id == viewer).ok_or(StatusCode::NOT_FOUND)?;
        let transport = if principal.scope == config::ViewerScope::CameraSource { Transport::Rtsp } else { Transport::WebRtc };
        let Some(e) = &self.enforcement else { return Err(StatusCode::NOT_FOUND); };
        Ok(json!({"revoked":e.store.revoked.contains(viewer), "persistence_healthy":!e.storage_failed,
            "media_control_ready":e.ready(transport, now),
            "tracked_sessions":e.sessions[transport as usize].owned.values().filter(|s| s.viewer == viewer).count()}))
    }
    pub fn plan(&mut self, transport: Transport, remote: &[RemoteSession], snapshot_started: Instant) -> Vec<String> {
        let Some(e) = &mut self.enforcement else { return Vec::new(); };
        let sessions = &mut e.sessions[transport as usize];
        let present: HashSet<_> = remote.iter().map(|s| s.id.as_str()).collect();
        // MediaMTX registers sessions before authorization. RTSP DESCRIBE uses a
        // connection ID, and SETUP uses the eventual media session ID. The next
        // snapshot naturally retires the connection-only admission.
        // An absent session in a list requested after admission has already retired,
        // even if negotiation failed before we ever observed it. An older request
        // must retain racing admissions; response completion time is not that barrier.
        sessions.owned.retain(|id, s| present.contains(id.as_str()) || s.admitted >= snapshot_started);
        for remote in remote {
            // An RTSP session is idle between SETUP and PLAY. Its path can still be empty.
            if transport == Transport::Rtsp && remote.state == "idle" { continue; }
            if let Some(owned) = sessions.owned.get_mut(&remote.id) {
                if remote.state != "read" || owned.path != remote.path { owned.invalid_mapping = true; }
            }
        }
        remote.iter().filter(|s| s.state == "read" && match sessions.owned.get(&s.id) {
            Some(owned) => e.storage_failed || e.store.revoked.contains(&owned.viewer) || owned.invalid_mapping,
            None => !sessions.bootstrapped || s.established,
        }).map(|s| s.id.clone()).collect()
    }
    pub fn still_forbidden(&self, transport: Transport, id: &str) -> bool {
        let Some(e) = &self.enforcement else { return false; };
        match e.sessions[transport as usize].owned.get(id) {
            Some(s) => e.storage_failed || e.store.revoked.contains(&s.viewer) || s.invalid_mapping,
            None => true,
        }
    }
    pub fn retired(&mut self, transport: Transport, id: &str) {
        if let Some(e) = &mut self.enforcement { e.sessions[transport as usize].owned.remove(id); }
    }
    pub fn synchronized(&mut self, transport: Transport, success: bool, now: Instant) {
        if let Some(e) = &mut self.enforcement {
            let sessions = &mut e.sessions[transport as usize];
            sessions.last_sync = success.then_some(now);
            if success { sessions.bootstrapped = true; }
        }
    }
}
