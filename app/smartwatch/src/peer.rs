//! Product control and committed-history admission on the existing Pairing.
use crate::{
    alerts::{Alerts, Change, ControlError},
    history::{ReadSummary, Storage},
    NoticeKey,
};
use connectivity::ble::{
    self,
    transfer::{HistoryDemand, HistoryStatus, OfferError, Peer, Transfer},
    BleServices, Listener, Pairing, Service, Uuid, Wake,
};
use recording::Range;
use settings::{CredentialProtection, CredentialStore, Store};
use std::time::{Duration, Instant, SystemTime};

const KEY_NAME: &str = "watch.peer-key";
const HISTORY_NAME: &str = "watch.history-id";
const LEASE: Duration = Duration::from_secs(60 * 60);

pub(crate) fn history_id(store: &mut impl Store) -> Option<u64> {
    let mut bytes = [0; 8];
    (store.get(HISTORY_NAME, &mut bytes) == Ok(Some(8)))
        .then(|| u64::from_le_bytes(bytes))
        .filter(|id| *id != 0)
}

pub(crate) fn commissioned_key(store: &mut impl CredentialStore, key: &mut [u8; 32]) -> bool {
    key.fill(0);
    let valid = store.protection() == CredentialProtection::OsProtected
        && store.get(KEY_NAME, key) == Ok(Some(key.len()))
        && key.iter().any(|byte| *byte != 0);
    if !valid {
        key.fill(0);
    }
    valid
}

fn service(index: u8) -> Service {
    fn uuid(last: u8) -> Uuid {
        Uuid([
            0x04, 0x33, 0xcd, 0xad, 0xe2, 0xb8, 0x42, 0x23, 0xa7, 0x79, 0x8d, 0xfb, 0xa8, 0x52,
            0x82, last,
        ])
    }
    Service {
        uuid: uuid(index),
        ingress: uuid(index + 1),
        egress: uuid(index + 2),
    }
}

pub(crate) fn listen(
    wake: impl Fn() + Send + Sync + 'static,
) -> Result<impl Listener, ble::PairingError> {
    ble::listen(
        BleServices {
            legacy: service(1),
            notifications: Some(service(4)),
        },
        Wake::Callback(Box::new(wake)),
    )
}

pub(crate) fn lease() -> Instant {
    Instant::now() + LEASE
}

fn reply(id: u32, result: Result<Change, ControlError>) -> [u8; 7] {
    let mut bytes = [1, 0x80, 0, 0, 0, 0, 0];
    bytes[2..6].copy_from_slice(&id.to_le_bytes());
    bytes[6] = match result {
        Ok(_) => 0,
        Err(ControlError::Invalid) => 1,
        Err(ControlError::Clock(os::clock::Error::Unsupported)) => 2,
        Err(ControlError::Clock(_)) => 3,
        Err(ControlError::StalePeer) => 4,
    };
    bytes
}

fn range_message(range: Range) -> [u8; 27] {
    let mut bytes = [0; 27];
    bytes[..2].copy_from_slice(&[1, 0x82]);
    bytes[2..10].copy_from_slice(&range.first.history_id.to_le_bytes());
    bytes[10..18].copy_from_slice(&range.first.record_id.to_le_bytes());
    bytes[18..26].copy_from_slice(&range.next.record_id.to_le_bytes());
    bytes[26] = u8::from(range.identity_ambiguous);
    bytes
}

fn history_status(error: recording::Error) -> HistoryStatus {
    match error {
        recording::Error::Expired => HistoryStatus::Expired,
        recording::Error::NotCommitted => HistoryStatus::NotCommitted,
        recording::Error::Incomplete => HistoryStatus::Incomplete,
        recording::Error::Corrupt
        | recording::Error::InvalidRecord
        | recording::Error::BufferTooSmall { .. } => HistoryStatus::Corrupt,
        recording::Error::AmbiguousIdentity => HistoryStatus::AmbiguousIdentity,
        recording::Error::WrongHistory => HistoryStatus::WrongHistory,
        _ => HistoryStatus::Unavailable,
    }
}

/// One bounded control response may wait behind the admitted transfer lane.
/// A new incoming command cannot apply while that response is occupied.
pub(crate) struct WatchPeer<'a, L: Listener> {
    pairing: Pairing<'a, L>,
    transfer: Transfer,
    grant: Option<Peer>,
    pending_reply: Option<(Peer, [u8; 7])>,
    next: Instant,
}

impl<'a, L: Listener> WatchPeer<'a, L> {
    pub(crate) fn new(pairing: Pairing<'a, L>) -> Self {
        Self {
            pairing,
            transfer: Transfer::default(),
            grant: None,
            pending_reply: None,
            next: Instant::now(),
        }
    }

    fn current(&self) -> Option<Peer> {
        self.pairing
            .authenticated_peer()
            .filter(|peer| self.transfer.peer() == Some(*peer))
    }

    pub(crate) fn view(&self) -> (Option<Peer>, bool) {
        let current = self.current();
        (current, current.is_some() && current == self.grant)
    }

    pub(crate) fn deadline(&self) -> Instant {
        self.next
    }
    pub(crate) fn expired(&self, now: Instant) -> bool {
        now >= self.pairing.expires()
    }

    fn observe(&mut self, alerts: &mut Alerts) {
        let peer = self.current();
        alerts.observe_peer(peer);
        if self.grant != peer {
            self.grant = None;
        }
        if self
            .pending_reply
            .is_some_and(|(owner, _)| Some(owner) != peer)
        {
            self.pending_reply = None;
        }
    }

    fn retire(&mut self, peer: Peer, now: Instant) {
        let _ = self.transfer.retire(&mut self.pairing, peer);
        self.pending_reply = None;
        self.grant = None;
        self.next = now;
    }

    /// Progress at most one transport turn per readiness event/deadline;
    /// notification and TLS readiness use Transfer's common scheduler.
    pub(crate) fn service(
        &mut self,
        now: Instant,
        wall: SystemTime,
        alerts: &mut Alerts,
        storage: Option<&mut Storage>,
        set_clock: impl FnMut(SystemTime) -> Result<(), os::clock::Error>,
    ) -> bool {
        self.observe(alerts);
        let ready = self.pairing.take_ready();
        if now < self.next && !ready {
            return false;
        }
        if let Some((peer, message)) = self.pending_reply {
            match self.transfer.offer_control(peer, &message, now) {
                Ok(_) => self.pending_reply = None,
                Err(OfferError::Busy) => {}
                Err(_) => self.retire(peer, now),
            }
        }
        let turn = self.transfer.service(&mut self.pairing, now);
        self.observe(alerts);
        let mut clock_changed = false;
        let mut progressed = false;
        if let Ok(turn) = turn {
            progressed = turn.progressed;
            if let Some(control) = turn.control {
                let peer = control.peer;
                if self.current() == Some(peer) && self.pending_reply.is_none() {
                    let result = alerts.control(peer, control.payload(), wall, set_clock);
                    clock_changed =
                        matches!(result, Ok(Change::Clock) | Err(ControlError::Clock(_)));
                    let message = reply(control.id, result);
                    match self.transfer.offer_control(peer, &message, now) {
                        Ok(_) => progressed = true,
                        Err(OfferError::Busy) => self.pending_reply = Some((peer, message)),
                        Err(_) => self.retire(peer, now),
                    }
                } else {
                    self.retire(peer, now);
                }
            }
            if let Some(demand) = self.transfer.take_history_request() {
                let allowed =
                    self.current() == Some(demand.peer) && self.grant == Some(demand.peer);
                if !allowed || !storage.is_some_and(|storage| storage.read(demand)) {
                    let _ = self
                        .transfer
                        .offer_history_status(demand, HistoryStatus::Unavailable);
                    progressed = true;
                }
            }
        }
        self.observe(alerts);
        self.next = self
            .transfer
            .next_wake(&self.pairing, Instant::now().max(now), progressed);
        clock_changed
    }

    pub(crate) fn dismiss(&mut self, key: NoticeKey, alerts: &mut Alerts, now: Instant) {
        if self.current() != Some(key.peer) {
            return;
        }
        if let Some(message) = alerts.dismiss(key) {
            if self.transfer.offer_control(key.peer, &message, now).is_ok() {
                alerts.dismiss_admitted(key);
                self.next = now;
            }
        }
    }

    /// Local consent grants history only to the displayed current generation.
    /// Revoking a partially sent or received history frame retires the stream.
    pub(crate) fn sync_action(
        &mut self,
        peer: Peer,
        granted: bool,
        range: Option<Range>,
        now: Instant,
    ) {
        if self.current() != Some(peer) || granted != (self.grant == Some(peer)) {
            return;
        }
        if granted {
            self.grant = None;
            if self.transfer.history_pending() || self.transfer.incoming_pending() {
                self.retire(peer, now);
            }
        } else if let Some(range) = range {
            if self
                .transfer
                .offer_control(peer, &range_message(range), now)
                .is_ok()
            {
                self.grant = Some(peer);
                self.next = now;
            }
        }
    }

    pub(crate) fn history_reply(
        &mut self,
        demand: HistoryDemand,
        result: Result<ReadSummary, recording::Error>,
        now: Instant,
    ) {
        if self.current() != Some(demand.peer) || self.grant != Some(demand.peer) {
            return;
        }
        let result = match result {
            Ok(read) if demand.offset as usize >= read.record.len => self
                .transfer
                .offer_history_status(demand, HistoryStatus::InvalidOffset),
            Ok(read) => self
                .transfer
                .offer_history(demand, read.record, &read.bytes),
            Err(error) => self
                .transfer
                .offer_history_status(demand, history_status(error)),
        };
        if result.is_ok() {
            self.next = now;
        } else if !matches!(result, Err(OfferError::StaleDemand | OfferError::StalePeer)) {
            self.retire(demand.peer, now);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use recording::Cursor;

    struct StoreFixture {
        protected: bool,
        bytes: Vec<u8>,
    }
    impl Store for StoreFixture {
        fn get(&mut self, key: &str, output: &mut [u8]) -> Result<Option<usize>, settings::Error> {
            assert!(matches!(key, KEY_NAME | HISTORY_NAME));
            if self.bytes.len() > output.len() {
                return Err(settings::Error::BufferTooSmall);
            }
            output[..self.bytes.len()].copy_from_slice(&self.bytes);
            Ok(Some(self.bytes.len()))
        }
        fn set(&mut self, _: &str, _: &[u8]) -> Result<(), settings::Error> {
            unreachable!()
        }
        fn remove(&mut self, _: &str) -> Result<(), settings::Error> {
            unreachable!()
        }
    }
    impl CredentialStore for StoreFixture {
        fn protection(&self) -> CredentialProtection {
            if self.protected {
                CredentialProtection::OsProtected
            } else {
                CredentialProtection::UnprotectedDevelopment
            }
        }
    }

    #[test]
    fn only_provisioned_history_and_protected_exact_keys_are_admitted() {
        let mut store = StoreFixture {
            protected: false,
            bytes: vec![7; 32],
        };
        let mut key = [1; 32];
        assert!(!commissioned_key(&mut store, &mut key));
        assert_eq!(key, [0; 32]);
        store.protected = true;
        assert!(commissioned_key(&mut store, &mut key));
        assert_eq!(key, [7; 32]);
        store.bytes = vec![0; 32];
        assert!(!commissioned_key(&mut store, &mut key));
        assert_eq!(key, [0; 32]);
        store.bytes = vec![9, 0, 0, 0, 0, 0, 0, 0];
        assert_eq!(history_id(&mut store), Some(9));
        assert!(!commissioned_key(&mut store, &mut key));
        assert_eq!(key, [0; 32]);
        store.bytes.truncate(7);
        assert_eq!(history_id(&mut store), None);
    }

    #[test]
    fn control_status_and_range_use_bounded_little_endian_payloads() {
        assert_eq!(
            reply(0x12345678, Ok(Change::Clock)),
            [1, 0x80, 0x78, 0x56, 0x34, 0x12, 0]
        );
        assert_eq!(
            reply(1, Err(ControlError::Clock(os::clock::Error::Unsupported)))[6],
            2
        );
        assert_eq!(
            range_message(Range {
                first: Cursor {
                    history_id: 9,
                    record_id: 2
                },
                next: Cursor {
                    history_id: 9,
                    record_id: 3
                },
                identity_ambiguous: false
            }),
            [1, 0x82, 9, 0, 0, 0, 0, 0, 0, 0, 2, 0, 0, 0, 0, 0, 0, 0, 3, 0, 0, 0, 0, 0, 0, 0, 0]
        );
    }
    #[test]
    #[ignore = "requires the native TLS profile and Python 3.13+ PSK support"]
    fn actual_tls_peer_controls_and_resumes_committed_health_history() {
        use crate::{
            history::tests::{make_summary, next_reply, TestNor},
            Alarm,
        };
        use connectivity::ble::{Link, PeripheralError};
        use std::{
            cell::Cell,
            io::{self, Read, Write},
            net::{Shutdown, TcpListener, TcpStream},
            process::{Child, Command, Stdio},
            sync::{mpsc, Arc, Mutex},
            time::UNIX_EPOCH,
        };

        struct Fragmented(TcpStream);
        impl Read for Fragmented {
            fn read(&mut self, bytes: &mut [u8]) -> io::Result<usize> {
                let count = bytes.len().min(20);
                self.0.read(&mut bytes[..count])
            }
        }
        impl Write for Fragmented {
            fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
                self.0.write(&bytes[..bytes.len().min(20)])
            }
            fn flush(&mut self) -> io::Result<()> {
                Ok(())
            }
        }
        impl Link for Fragmented {
            fn abort(&mut self) {
                let _ = self.0.shutdown(Shutdown::Both);
            }
        }
        struct Loopback(TcpListener);
        impl Listener for Loopback {
            type Transport = Fragmented;
            fn accept(&mut self) -> Result<Option<Fragmented>, PeripheralError> {
                match self.0.accept() {
                    Ok((stream, _)) => {
                        stream
                            .set_nonblocking(true)
                            .map_err(|_| PeripheralError::Io)?;
                        stream.set_nodelay(true).map_err(|_| PeripheralError::Io)?;
                        Ok(Some(Fragmented(stream)))
                    }
                    Err(error) if error.kind() == io::ErrorKind::WouldBlock => Ok(None),
                    Err(_) => Err(PeripheralError::Io),
                }
            }
            fn idle_retry_at(&self) -> Option<Instant> {
                Some(Instant::now() + Duration::from_millis(15))
            }
        }
        struct Client(Child);
        impl Drop for Client {
            fn drop(&mut self) {
                let _ = self.0.kill();
                let _ = self.0.wait();
            }
        }
        let (wake, wait) = mpsc::sync_channel(4);
        let mut storage = Storage::start(
            TestNor {
                bytes: Arc::new(Mutex::new(vec![0xff; 8192])),
                gate: None,
            },
            99,
            move || {
                let _ = wake.try_send(());
            },
        )
        .unwrap();
        assert!(matches!(
            next_reply(&mut storage, &wait),
            crate::history::Reply::Ready { .. }
        ));
        assert!(storage.commit(make_summary(0, recording::Gap::None)));
        let crate::history::Reply::Commit {
            result: Ok((_, range, _)),
            ..
        } = next_reply(&mut storage, &wait)
        else {
            panic!("committed summary")
        };
        let mut identity = tls::open().expect("select the native TLS qualification profile");
        identity.reserve_connection_buffers(1).unwrap();
        let listener = TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0)).unwrap();
        listener.set_nonblocking(true).unwrap();
        let port = listener.local_addr().unwrap().port();
        let deadline = Instant::now() + Duration::from_secs(20);
        let pairing =
            Pairing::with_key(Loopback(listener), &identity, &[7; 32], deadline, false).unwrap();
        let mut peer = WatchPeer::new(pairing);
        let python =
            std::env::var_os("NXRS_TEST_PYTHON").expect("set Python 3.13+ with TLS-PSK support");
        let mut child = Client(
            Command::new(python)
                .arg(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/peer.py"))
                .arg(port.to_string())
                .stdin(Stdio::piped())
                .spawn()
                .unwrap(),
        );
        let wall = Cell::new(UNIX_EPOCH + Duration::from_secs(100));
        let mut alerts = Alerts::default();
        let mut first_key = None;
        let mut sync_granted = false;
        loop {
            let now = Instant::now();
            assert!(now < deadline, "watch peer timed out");
            if let Some(crate::history::Reply::Read { demand, result }) = storage.poll() {
                peer.history_reply(demand, result, now);
            }
            peer.service(now, wall.get(), &mut alerts, Some(&mut storage), |new| {
                wall.set(new);
                Ok(())
            });
            let (_, unread, notice, alarm) = alerts.view();
            if unread == Some(2) {
                let notice = notice.unwrap();
                assert_eq!(notice.title(), b"CALL HOME");
                first_key = Some(notice.key);
                peer.dismiss(notice.key, &mut alerts, now);
            } else if unread == Some(0) && !sync_granted {
                let first = first_key.unwrap();
                peer.sync_action(first.peer, false, Some(range), now);
                sync_granted = peer.view().1;
            } else if unread == Some(1)
                && notice.is_some_and(|notice| notice.key.peer != first_key.unwrap().peer)
            {
                let notice = notice.unwrap();
                assert_eq!(notice.title(), b"NEW PEER");
                assert!(!peer.view().1);
                // A local gesture captured against the retired generation cannot act now.
                let first = first_key.unwrap();
                peer.dismiss(first, &mut alerts, now);
                peer.sync_action(first.peer, false, Some(range), now);
                assert!(!peer.view().1);
                assert_eq!(alerts.view().2.unwrap().key, notice.key);
                assert_eq!(wall.get(), UNIX_EPOCH + Duration::from_secs(120));
                assert_eq!(alarm, Alarm::Armed(180));
                // Allow the independent peer to finish checking the invalid update response.
                let _ = child.0.stdin.take().unwrap().write_all(b"done\n");
                break;
            }
            let until = peer.deadline().min(deadline);
            let wait_duration = until.saturating_duration_since(Instant::now());
            if !wait_duration.is_zero() {
                let _ = wait.recv_timeout(wait_duration.min(Duration::from_millis(30)));
            }
        }
        // Continue owner turns until the independently parsed final response has flushed.
        loop {
            if let Some(status) = child.0.try_wait().unwrap() {
                assert!(status.success());
                break;
            }
            let now = Instant::now();
            assert!(now < deadline);
            peer.service(now, wall.get(), &mut alerts, Some(&mut storage), |new| {
                wall.set(new);
                Ok(())
            });
            if peer.deadline() > now {
                let _ = wait.recv_timeout(Duration::from_millis(15));
            }
        }
        storage.stop().unwrap();
        assert!(sync_granted);
    }
}
