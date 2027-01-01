//! Managed station lifecycle over the provider's existing control worker.
use crate::{
    Command, Completion, Credentials, DeliveryError, Error, Event, EventKind, LinkState,
    OperationId, Passphrase, ProviderStatus, ReconnectError, Reconnector, Rejected, SessionId,
    Ssid, Wifi,
};
use messaging::{bounded, Inbox};
use std::{
    num::NonZeroU32,
    sync::mpsc::{TryRecvError, TrySendError},
    time::{Duration, Instant},
};

/// Lifecycle and readiness of a managed station session.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StationStatus {
    /// Association or reconnection is in progress.
    Connecting,
    /// The managed station currently has IP connectivity.
    Online,
    /// The station owner has stopped.
    Stopped,
    /// The managed station reached a terminal failure.
    Failed(ReconnectError),
}

/// Managed station status and native interface identity.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StationState {
    /// Native interface index, when available.
    pub interface_index: Option<NonZeroU32>,
    /// Current managed station status.
    pub status: StationStatus,
    /// Changes after every observed loss of an addressed route.
    pub generation: u64,
}
impl StationState {
    /// Whether the station has an online route.
    pub fn ready(self) -> bool {
        self.status == StationStatus::Online
    }
}

/// The caller services notifications and deadlines on its existing wait
/// point. The original provider worker owns all native device operations.
pub trait Station {
    /// Read the retained station state.
    fn state(&self) -> StationState;
    /// Advance association or recovery on the owner task at the supplied monotonic time.
    fn poll(&mut self, now: Instant) -> Result<(), ReconnectError>;
    /// Return the next progress deadline, or `None` when no timed work is pending.
    fn next_service(&self) -> Option<Instant>;
    /// Stop and retire the managed station, returning any retained failure.
    fn stop(&mut self) -> Result<(), ReconnectError>;
}

#[derive(Clone, Copy, Debug)]
struct StationEvent {
    session: SessionId,
    kind: StationEventKind,
}
#[derive(Clone, Copy, Debug)]
enum StationEventKind {
    Status(ProviderStatus),
    LinkChanged(LinkState),
    Completed {
        operation: OperationId,
        result: Result<Completion, Error>,
    },
}
impl StationEventKind {
    fn from_event(kind: EventKind) -> Option<Self> {
        Some(match kind {
            EventKind::Status(status) => Self::Status(status),
            EventKind::LinkChanged(link) => Self::LinkChanged(link),
            EventKind::Completed { operation, result } => Self::Completed { operation, result },
            EventKind::ScanResult { .. } => return None,
        })
    }
}
impl StationEvent {
    fn into_event(self) -> Event {
        let kind = match self.kind {
            StationEventKind::Status(status) => EventKind::Status(status),
            StationEventKind::LinkChanged(link) => EventKind::LinkChanged(link),
            StationEventKind::Completed { operation, result } => {
                EventKind::Completed { operation, result }
            }
        };
        Event {
            session: self.session,
            kind,
        }
    }
}

fn command(ssid: Ssid, credentials: &Credentials) -> Result<Command, Error> {
    let credentials = match credentials {
        Credentials::Open => Credentials::Open,
        Credentials::Wpa2Personal(passphrase) => {
            let text =
                std::str::from_utf8(passphrase.as_bytes()).map_err(|_| Error::InvalidConfig)?;
            Credentials::Wpa2Personal(Passphrase::new(text)?)
        }
    };
    Ok(Command::Connect { ssid, credentials })
}

/// Open the configured managed station with a nonblocking wake callback for the existing owner.
pub fn open_station(
    ssid: Ssid,
    credentials: Credentials,
    wake: impl Fn() + Send + Sync + 'static,
) -> Result<impl Station, Error> {
    // Station-only consumers have no scan operations, but must retain ordered
    // link changes and completions, even across a complete offline/online cycle.
    let (sender, events) = bounded(8);
    let controller = crate::open(move |event| {
        let Some(kind) = StationEventKind::from_event(event.kind) else {
            return Ok(());
        };
        let result = sender
            .try_send(StationEvent {
                session: event.session,
                kind,
            })
            .map_err(|error| Rejected {
                value: event,
                error: match error {
                    TrySendError::Full(_) => DeliveryError::Full,
                    TrySendError::Disconnected(_) => DeliveryError::Closed,
                },
            });
        wake();
        result
    })?;
    Ok(Managed {
        link: Reconnector::new(controller, move || command(ssid, &credentials)),
        events,
        origin: Instant::now(),
        fault: None,
    })
}

struct Managed<D, F> {
    link: Reconnector<D, F>,
    events: Inbox<StationEvent>,
    origin: Instant,
    fault: Option<StationState>,
}

impl<D: Wifi, F: FnMut() -> Result<Command, Error>> Managed<D, F> {
    fn elapsed(&self, now: Instant) -> u64 {
        now.saturating_duration_since(self.origin).as_millis() as u64
    }
    fn provider_state(&self) -> StationState {
        let status = match self.link.status() {
            ProviderStatus::Failed(error) => {
                StationStatus::Failed(ReconnectError::ProviderFault(error))
            }
            ProviderStatus::Stopped | ProviderStatus::Stopping => StationStatus::Stopped,
            _ if let Some(error) = self.link.provider_fault() => {
                StationStatus::Failed(ReconnectError::ProviderFault(error))
            }
            _ if let Some(error) = self.link.terminal_error() => {
                StationStatus::Failed(ReconnectError::Terminal(error))
            }
            _ if self.link.link() == LinkState::Addressed => StationStatus::Online,
            _ => StationStatus::Connecting,
        };
        StationState {
            interface_index: self.link.interface_index(),
            status,
            generation: self.link.stats().link_losses,
        }
    }
    fn remember_fault(&mut self, before: StationState, error: ReconnectError) {
        if self.fault.is_some() {
            return;
        }
        let after = self.provider_state();
        let generation = if before.ready() && before.generation == after.generation {
            after.generation.wrapping_add(1)
        } else {
            after.generation
        };
        self.fault = Some(StationState {
            interface_index: None,
            status: StationStatus::Failed(error),
            generation,
        });
    }
    fn drive(&mut self, now: Instant) -> Result<(), ReconnectError> {
        let elapsed = self.elapsed(now);
        let mut result = Ok(());
        for _ in 0..16 {
            match self.events.try_recv() {
                Ok(event) => {
                    let admitted = self.link.on_event(event.into_event(), elapsed);
                    result = result.and(admitted);
                }
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => {
                    if self.link.status() != ProviderStatus::Stopped {
                        result = result.and(Err(ReconnectError::Closed));
                    }
                    break;
                }
            }
        }
        let polled = self.link.poll(elapsed);
        result.and(polled)
    }
}

impl<D: Wifi, F: FnMut() -> Result<Command, Error>> Station for Managed<D, F> {
    fn state(&self) -> StationState {
        self.fault.unwrap_or_else(|| self.provider_state())
    }
    fn poll(&mut self, now: Instant) -> Result<(), ReconnectError> {
        if let Some(StationState {
            status: StationStatus::Failed(error),
            ..
        }) = self.fault
        {
            return Err(error);
        }
        let before = self.provider_state();
        if let Err(error) = self.drive(now) {
            self.remember_fault(before, error);
            return Err(error);
        }
        Ok(())
    }
    fn next_service(&self) -> Option<Instant> {
        if self.fault.is_some() {
            return None;
        }
        self.link
            .next_deadline_ms()
            .map(|ms| self.origin + Duration::from_millis(ms))
    }
    fn stop(&mut self) -> Result<(), ReconnectError> {
        let before = self.state();
        let mut result = self
            .link
            .request_disconnect_and_stop(self.elapsed(Instant::now()));
        let until = Instant::now() + Duration::from_secs(35);
        while self.link.status() != ProviderStatus::Stopped && Instant::now() < until {
            let poll = self.drive(Instant::now());
            result = result.and(poll);
            // Preserve the bounded shutdown reconciliation cadence.
            std::thread::park_timeout(Duration::from_millis(5));
        }
        let joined = self.link.finish();
        let result = result.and(joined);
        if let Err(error) = result {
            self.remember_fault(before, error);
        }
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Capabilities, Controller, CredentialStorage, Request};

    struct Device(ProviderStatus);

    impl Wifi for Device {
        fn session(&self) -> SessionId {
            SessionId::new(1).unwrap()
        }
        fn interface_index(&self) -> Option<core::num::NonZeroU32> {
            core::num::NonZeroU32::new(2)
        }
        fn capabilities(&self) -> Capabilities {
            Capabilities {
                scan: false,
                open_network: true,
                wpa2_personal: true,
                credential_storage: CredentialStorage::Volatile,
            }
        }
        fn status(&self) -> ProviderStatus {
            self.0
        }
        fn fault(&self) -> Option<Error> {
            None
        }
        fn submit(&mut self, _: Request) -> Result<(), Rejected<Command, Error>> {
            Ok(())
        }
        fn request_stop(&mut self) -> Result<(), Error> {
            self.0 = ProviderStatus::Stopped;
            Ok(())
        }
        fn finish(&mut self) -> Result<(), Error> {
            assert_eq!(self.0, ProviderStatus::Stopped);
            Ok(())
        }
    }

    #[test]
    fn station_transport_excludes_scan_payloads() {
        assert!(core::mem::size_of::<StationEvent>() < core::mem::size_of::<Event>());
        assert!(StationEventKind::from_event(EventKind::ScanResult {
            operation: OperationId::new(1).unwrap(),
            access_point: crate::AccessPoint {
                ssid: Some(Ssid::new(b"test").unwrap()),
                security: crate::Security::Open,
                rssi_dbm: None,
            },
        })
        .is_none());
    }

    #[test]
    fn addressed_loss_changes_generation_even_when_recovered_in_one_turn() {
        let (send, events) = bounded(8);
        let origin = Instant::now();
        let mut session = Managed {
            link: Reconnector::new(Controller::new(Device(ProviderStatus::Ready)), || {
                command(Ssid::new(b"test").unwrap(), &Credentials::Open)
            }),
            events,
            origin,
            fault: None,
        };
        session.poll(origin).unwrap();
        let emit = |link| {
            send.try_send(StationEvent {
                session: SessionId::new(1).unwrap(),
                kind: StationEventKind::LinkChanged(link),
            })
            .unwrap()
        };
        emit(LinkState::Addressed);
        session.poll(origin).unwrap();
        let first = session.state();
        assert!(first.ready());
        assert_eq!(first.interface_index, core::num::NonZeroU32::new(2));
        emit(LinkState::Disconnected);
        emit(LinkState::Addressed);
        session.poll(origin).unwrap();
        let recovered = session.state();
        assert!(recovered.ready());
        assert_eq!(recovered.generation, first.generation + 1);

        drop(send);
        let error = session.poll(origin).unwrap_err();
        assert_eq!(error, ReconnectError::Closed);
        let fault = session.state();
        assert_eq!(fault.status, StationStatus::Failed(error));
        assert_eq!(fault.generation, recovered.generation + 1);
        assert_eq!(session.next_service(), None);
        assert_eq!(session.poll(origin), Err(error));
        assert_eq!(session.state(), fault);
    }
}
