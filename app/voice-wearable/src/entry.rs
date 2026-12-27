//! Compose the voice owner with the profile-selected firmware capabilities.
#![forbid(unsafe_code)]

use crate::{MAX_BATCH_BYTES, PeerError, StartError, Voice, ble::BleAssistant, runtime};
use connectivity::ble::{self, BleServices, Listener, Pairing, Service, Uuid, Wake};
use led::Device as _;
use recording::{History, Retention};
use settings::{CredentialProtection, CredentialStore, Store};
use std::time::{Duration, Instant};

const HISTORY_ID: &str = "voice.history-id";
const ASSISTANT_KEY: &str = "voice.assistant-key";
const LEASE: Duration = Duration::from_secs(60 * 60);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EntryError {
    Settings(settings::Error),
    HistoryIdentity,
    Flash(flash::Error),
    Recording(recording::Error),
    Workspace,
    Feedback(led::DeviceError),
    Voice(StartError),
    Owner(runtime::RunError),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum AssistantError {
    Unavailable,
    Settings(settings::Error),
    Credentials,
    Pairing(ble::PairingError),
    Tls(tls::Error),
}

fn history_id(store: &mut impl Store) -> Result<u64, EntryError> {
    let mut bytes = [0; 8];
    let length = store
        .get(HISTORY_ID, &mut bytes)
        .map_err(EntryError::Settings)?;
    let id = u64::from_le_bytes(bytes);
    match length {
        Some(8) if id != 0 => Ok(id),
        _ => Err(EntryError::HistoryIdentity),
    }
}

fn open_history<P: flash::Partition>(
    store: &mut impl Store,
    open: impl FnOnce() -> Result<P, flash::Error>,
) -> Result<History<P>, EntryError> {
    let id = history_id(store)?;
    History::open(open().map_err(EntryError::Flash)?, id, Retention::Preserve)
        .map_err(EntryError::Recording)
}

fn assistant_key(
    store: &mut impl CredentialStore,
    key: &mut [u8; 32],
) -> Result<(), AssistantError> {
    key.fill(0);
    if store.protection() != CredentialProtection::OsProtected {
        return Err(AssistantError::Credentials);
    }
    let result = store.get(ASSISTANT_KEY, key);
    if result == Ok(Some(key.len())) && key.iter().any(|&byte| byte != 0) {
        return Ok(());
    }
    key.fill(0);
    result.map_err(AssistantError::Settings)?;
    Err(AssistantError::Credentials)
}

fn service(index: u8) -> Service {
    fn uuid(last: u8) -> Uuid {
        Uuid([
            0x04, 0x33, 0xcd, 0xad, 0xe2, 0xb8, 0x42, 0x23, 0xa7, 0x79, 0x8d, 0xfb, 0xa8, 0x52,
            0x81, last,
        ])
    }
    Service {
        uuid: uuid(index),
        ingress: uuid(index + 1),
        egress: uuid(index + 2),
    }
}

fn open_listener(events: &runtime::Events) -> Result<impl Listener, AssistantError> {
    let events = events.clone();
    ble::listen(
        BleServices {
            legacy: service(1),
            notifications: Some(service(4)),
        },
        Wake::Callback(Box::new(move || events.peer_ready())),
    )
    .map_err(AssistantError::Pairing)
}

pub fn run() -> Result<(), EntryError> {
    run_with_providers(settings::open_credentials, tls::open)
}

/// Compose the same product with caller-supplied credential and TLS providers.
/// The credential store must satisfy the normal protected-custody policy.
pub fn run_with_providers<C: CredentialStore>(
    mut open_credentials: impl FnMut() -> Result<C, settings::Error>,
    open_tls: impl FnOnce() -> Result<tls::Identity, tls::Error>,
) -> Result<(), EntryError> {
    let mut commissioned_key = |key: &mut [u8; 32]| {
        let mut store = open_credentials().map_err(AssistantError::Settings)?;
        assistant_key(&mut store, key)
    };
    let history = open_history(
        &mut settings::open().map_err(EntryError::Settings)?,
        flash::open,
    )?;
    let mut batch = [0; MAX_BATCH_BYTES];
    let mut scratch = Vec::new();
    scratch
        .try_reserve_exact(history.min_scratch_bytes())
        .map_err(|_| EntryError::Workspace)?;
    scratch.resize(history.min_scratch_bytes(), 0);
    let indicator = device::led::led().open().map_err(EntryError::Feedback)?;
    let (events, inbox) = runtime::events();

    let mut key = [0; 32];
    let prepared = (|| {
        if !ble::AVAILABLE {
            return Err(AssistantError::Unavailable);
        }
        commissioned_key(&mut key)?;
        let listener = open_listener(&events)?;
        let mut identity = open_tls().map_err(AssistantError::Tls)?;
        identity
            .reserve_connection_buffers(1)
            .map_err(AssistantError::Tls)?;
        Ok((listener, identity))
    })();
    let (listener, identity) = match prepared {
        Ok((listener, identity)) => (Some(listener), Some(identity)),
        Err(error) => {
            eprintln!("voice assistant unavailable: {error:?}");
            (None, None)
        }
    };
    let peer = listener
        .zip(identity.as_ref())
        .and_then(|(listener, identity)| {
            let pairing =
                Pairing::with_key(listener, identity, &key, Instant::now() + LEASE, false)
                    .inspect_err(|error| eprintln!("voice assistant unavailable: {error:?}"))
                    .ok()?;
            let wakes = events.clone();
            Some(BleAssistant::renewable(pairing, move || {
                let mut key = [0; 32];
                let result = (|| {
                    commissioned_key(&mut key)?;
                    let listener = open_listener(&wakes)?;
                    Pairing::with_key(listener, identity, &key, Instant::now() + LEASE, false)
                        .map_err(AssistantError::Pairing)
                })();
                key.fill(0);
                result
                    .inspect_err(|error| eprintln!("voice assistant unavailable: {error:?}"))
                    .map_err(|_| PeerError::Closed)
            }))
        });
    key.fill(0);

    let voice = Voice::new(history, peer, &mut batch, &mut scratch).map_err(EntryError::Voice)?;
    let (_, result) = runtime::run_devices(
        voice,
        events,
        inbox,
        indicator,
        device::button::button(),
        device::audio::audio(),
        device::battery::primary_battery(),
    );
    result.map_err(EntryError::Owner)
}

#[cfg(test)]
#[path = "../tests/entry/mod.rs"]
mod tests;
