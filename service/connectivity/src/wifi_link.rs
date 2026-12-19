use crate::{Error, LinkState, Route, Session, Status};
use std::{
    sync::mpsc::{sync_channel, Receiver, TryRecvError, TrySendError},
    time::{Duration, Instant},
};
use wifi::{
    Command, Credentials, DeliveryError, Event, Passphrase, ProviderStatus, ReconnectError,
    Reconnector, Rejected, Ssid,
};

fn command(ssid: Ssid, password: &[u8]) -> Result<Command, wifi::Error> {
    let credentials = if password.is_empty() {
        Credentials::Open
    } else {
        let password = std::str::from_utf8(password).map_err(|_| wifi::Error::InvalidConfig)?;
        Credentials::Wpa2Personal(Passphrase::new(password)?)
    };
    Ok(Command::Connect { ssid, credentials })
}

pub fn open(
    ssid: &[u8],
    password: &[u8],
    wake: impl Fn() + Send + Sync + 'static,
) -> Result<impl Session, Error> {
    let device_error = |error| match error {
        wifi::Error::Unsupported => Error::unsupported(Route::Wifi),
        other => Error::wifi(ReconnectError::Device(other)),
    };
    let ssid = Ssid::new(ssid).map_err(device_error)?;
    command(ssid, password).map_err(device_error)?;
    let mut bytes = [0; 63];
    let length = password.len();
    bytes[..length].copy_from_slice(password);

    // Reuse the existing bounded HAL event delivery and caller wakeup. No
    // connectivity worker is needed; the HAL owns device execution.
    let (sender, events) = sync_channel(8);
    let controller = wifi::open(move |event| {
        let result = sender.try_send(event).map_err(|error| match error {
            TrySendError::Full(value) => Rejected {
                value,
                error: DeliveryError::Full,
            },
            TrySendError::Disconnected(value) => Rejected {
                value,
                error: DeliveryError::Closed,
            },
        });
        wake();
        result
    })
    .map_err(device_error)?;
    Ok(Managed {
        link: Reconnector::new(controller, move || command(ssid, &bytes[..length])),
        events,
        origin: Instant::now(),
        fault: None,
    })
}

struct Managed<D, F> {
    link: Reconnector<D, F>,
    events: Receiver<Event>,
    origin: Instant,
    fault: Option<LinkState>,
}

impl<D: wifi::Wifi, F: FnMut() -> Result<Command, wifi::Error>> Managed<D, F> {
    fn elapsed(&self, now: Instant) -> u64 {
        now.saturating_duration_since(self.origin).as_millis() as u64
    }
    fn provider_state(&self) -> LinkState {
        let status = match self.link.status() {
            ProviderStatus::Failed(error) => {
                Status::Failed(Error::wifi(ReconnectError::ProviderFault(error)))
            }
            ProviderStatus::Stopped | ProviderStatus::Stopping => Status::Stopped,
            _ if let Some(error) = self.link.provider_fault() => {
                Status::Failed(Error::wifi(ReconnectError::ProviderFault(error)))
            }
            _ if let Some(error) = self.link.terminal_error() => {
                Status::Failed(Error::wifi(ReconnectError::Terminal(error)))
            }
            _ if self.link.link() == wifi::LinkState::Addressed => Status::Online { address: None },
            _ => Status::Connecting,
        };
        LinkState {
            route: Route::Wifi,
            interface_index: self.link.interface_index(),
            status,
            generation: self.link.stats().link_losses,
        }
    }
    fn remember_fault(&mut self, before: LinkState, error: Error) {
        if self.fault.is_some() {
            return;
        }
        let after = self.provider_state();
        let generation = if before.ready() && before.generation == after.generation {
            after.generation.wrapping_add(1)
        } else {
            after.generation
        };
        self.fault = Some(LinkState {
            route: Route::Wifi,
            interface_index: None,
            status: Status::Failed(error),
            generation,
        });
    }
    fn drive(&mut self, now: Instant) -> Result<(), Error> {
        let elapsed = self.elapsed(now);
        let mut result = Ok(());
        for _ in 0..16 {
            match self.events.try_recv() {
                Ok(event) => {
                    let admitted = self.link.on_event(event, elapsed).map_err(Error::wifi);
                    result = result.and(admitted);
                }
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => {
                    if self.link.status() != ProviderStatus::Stopped {
                        result = result.and(Err(Error::closed()));
                    }
                    break;
                }
            }
        }
        let polled = self.link.poll(elapsed).map_err(Error::wifi);
        result.and(polled)
    }
}

impl<D: wifi::Wifi, F: FnMut() -> Result<Command, wifi::Error>> Session for Managed<D, F> {
    fn state(&self) -> LinkState {
        self.fault.unwrap_or_else(|| self.provider_state())
    }
    fn poll(&mut self, now: Instant) -> Result<(), Error> {
        if let Some(LinkState {
            status: Status::Failed(error),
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
    fn stop(&mut self) -> Result<(), Error> {
        let before = self.state();
        let mut result = self
            .link
            .request_disconnect_and_stop(self.elapsed(Instant::now()))
            .map_err(Error::wifi);
        let until = Instant::now() + Duration::from_secs(35);
        while self.link.status() != ProviderStatus::Stopped && Instant::now() < until {
            let poll = self.drive(Instant::now());
            result = result.and(poll);
            // Preserve the bounded shutdown reconciliation cadence.
            std::thread::park_timeout(Duration::from_millis(5));
        }
        let joined = self.link.finish().map_err(Error::wifi);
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
    use wifi::{Capabilities, Controller, CredentialStorage, EventKind, Request, SessionId};

    struct Device(ProviderStatus);

    impl wifi::Wifi for Device {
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
        fn fault(&self) -> Option<wifi::Error> {
            None
        }
        fn submit(&mut self, _: Request) -> Result<(), Rejected<Command, wifi::Error>> {
            Ok(())
        }
        fn request_stop(&mut self) -> Result<(), wifi::Error> {
            self.0 = ProviderStatus::Stopped;
            Ok(())
        }
        fn finish(&mut self) -> Result<(), wifi::Error> {
            assert_eq!(self.0, ProviderStatus::Stopped);
            Ok(())
        }
    }

    #[test]
    fn addressed_loss_changes_generation_even_when_recovered_in_one_turn() {
        let (send, events) = sync_channel(8);
        let origin = Instant::now();
        let mut session = Managed {
            link: Reconnector::new(Controller::new(Device(ProviderStatus::Ready)), || {
                command(Ssid::new(b"test").unwrap(), b"")
            }),
            events,
            origin,
            fault: None,
        };
        session.poll(origin).unwrap();
        let emit = |link| {
            send.try_send(Event {
                session: SessionId::new(1).unwrap(),
                kind: EventKind::LinkChanged(link),
            })
            .unwrap()
        };
        emit(wifi::LinkState::Addressed);
        session.poll(origin).unwrap();
        let first = session.state();
        assert!(first.ready());
        assert_eq!(
            first.egress(),
            Ok(crate::Egress::Interface(
                core::num::NonZeroU32::new(2).unwrap()
            ))
        );
        emit(wifi::LinkState::Disconnected);
        emit(wifi::LinkState::Addressed);
        session.poll(origin).unwrap();
        let recovered = session.state();
        assert!(recovered.ready());
        assert_eq!(recovered.generation, first.generation + 1);

        drop(send);
        let error = session.poll(origin).unwrap_err();
        assert_eq!(error.kind(), crate::ErrorKind::Closed);
        let fault = session.state();
        assert_eq!(fault.status, Status::Failed(error));
        assert_eq!(fault.generation, recovered.generation + 1);
        assert_eq!(session.next_service(), None);
        assert_eq!(session.poll(origin), Err(error));
        assert_eq!(session.state(), fault);
    }
}
