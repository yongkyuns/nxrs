//! Authenticated motion commands for the virtual robot. The existing worker
//! owns the BLE/TLS connection; the controller reads one bounded atomic slot.
use connectivity::ble::{self, BleServices, Listener, Pairing, PairingError, Service, Uuid, Wake};
use std::io::{self, Read, Write};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{mpsc, Arc};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

const fn uuid(id: u8) -> Uuid {
    Uuid([
        0x4e, 0x58, 0x52, 0x53, 0x0d, 0x55, 0x40, 0x00, 0x80, 0, 0, 0, 0, 0, 0, id,
    ])
}

const LEASE_MS: u32 = 250;
const LEASE: Duration = Duration::from_millis(LEASE_MS as u64);
const REQUEST_INTERVAL: Duration = Duration::from_millis(100);
const POLL_INTERVAL: Duration = Duration::from_millis(15);
const PAIRING_LIFETIME: Duration = Duration::from_secs(3600);

// The shared 19 KiB reservation used by the tracker TLS owner covers
// synchronous SDK work; no cryptography executes in the controller.
const STACK_BYTES: usize = 19 * 1024;

#[derive(Default)]
struct Shared {
    command: AtomicU32,
    stop: AtomicBool,
}

#[derive(Default)]
struct Counts {
    connections: u32,
    received: u32,
    invalid: u32,
    retired: u32,
}

pub(crate) struct Commands {
    shared: Arc<Shared>,
    epoch: Instant,
    task: Option<JoinHandle<io::Result<Counts>>>,
    key: Option<[u8; 32]>,
    applied: [u32; 5],
    expired: u32,
}

impl Commands {
    pub(crate) fn start() -> Result<Self, PairingError> {
        let shared = Arc::new(Shared::default());
        let epoch = Instant::now();
        let (ready, opened) = mpsc::sync_channel(1);
        let own = Arc::clone(&shared);
        let task = thread::Builder::new()
            .name("ble-command".into())
            .stack_size(STACK_BYTES)
            .spawn(move || {
                let result = run(&own, epoch, ready);
                own.command.store(0, Ordering::Release);
                result
            })
            .map_err(|_| PairingError::Ble(ble::PeripheralError::Unavailable))?;
        let mut commands = Self {
            shared,
            epoch,
            task: Some(task),
            key: None,
            applied: [0; 5],
            expired: 0,
        };
        commands.key = Some(
            opened
                .recv()
                .map_err(|_| PairingError::Ble(ble::PeripheralError::Io))??,
        );
        Ok(commands)
    }

    /// Send the temporary key once over the already acquired binary USB
    /// console. It is not part of the diagnostic report or command line.
    pub(crate) fn provision(&mut self, output: &mut impl Write) -> io::Result<()> {
        let mut key = self.key.take().ok_or(io::ErrorKind::NotConnected)?;
        let result = output.write_all(&key);
        key.fill(0);
        result
    }

    pub(crate) fn velocity(&mut self) -> [f32; 3] {
        let stamp = self.shared.command.load(Ordering::Acquire);
        let now = Instant::now();
        let elapsed = milliseconds(self.epoch, now).saturating_sub(stamp >> 3);
        let valid = elapsed < LEASE_MS && now < self.epoch + PAIRING_LIFETIME;
        if stamp & 7 != 0
            && !valid
            && self
                .shared
                .command
                .compare_exchange(stamp, 0, Ordering::AcqRel, Ordering::Acquire)
                .is_ok()
        {
            self.expired += 1;
        }
        let code = if valid { stamp & 7 } else { 0 };
        self.applied[code as usize] += 1;
        match code {
            1 => [0.25, 0.0, 0.0],
            2 => [0.25, 0.0, 0.5],
            3 => [-0.15, 0.0, 0.0],
            4 => [0.25, 0.0, -0.5],
            _ => [0.0; 3],
        }
    }

    pub(crate) fn finish(mut self, output: &mut impl Write) -> io::Result<()> {
        let counts = self.stop()?;
        writeln!(
            output,
            "MICRODUCK_BLE links={} writes={} invalid={} retired={} stopped_ticks={} forward_ticks={} left_ticks={} reverse_ticks={} right_ticks={} expired_commands={}",
            counts.connections, counts.received, counts.invalid, counts.retired,
            self.applied[0], self.applied[1], self.applied[2], self.applied[3], self.applied[4], self.expired,
        )
    }

    fn stop(&mut self) -> io::Result<Counts> {
        if let Some(mut key) = self.key.take() {
            key.fill(0);
        }
        self.shared.command.store(0, Ordering::Release);
        let Some(task) = self.task.take() else {
            return Ok(Counts::default());
        };
        self.shared.stop.store(true, Ordering::Release);
        task.thread().unpark();
        task.join().map_err(|_| io::ErrorKind::Other)?
    }
}

impl Drop for Commands {
    fn drop(&mut self) {
        let _ = self.stop();
    }
}

type Ready = mpsc::SyncSender<Result<[u8; 32], PairingError>>;

fn run(shared: &Shared, epoch: Instant, ready: Ready) -> io::Result<Counts> {
    let setup = || {
        os::execution::configure_current(os::execution::Priority::Background)
            .map_err(|_| PairingError::Ble(ble::PeripheralError::Unavailable))?;
        let listener = ble::listen(
            BleServices {
                legacy: Service {
                    uuid: uuid(1),
                    ingress: uuid(2),
                    egress: uuid(3),
                },
                notifications: None,
            },
            Wake::Thread(thread::current()),
        )?;
        let mut identity = tls::open().map_err(PairingError::Tls)?;
        identity
            .reserve_connection_buffers(1)
            .map_err(PairingError::Tls)?;
        Ok::<_, PairingError>((listener, identity))
    };
    let (listener, identity) = match setup() {
        Ok(value) => value,
        Err(error) => {
            let _ = ready.send(Err(error));
            return Ok(Counts::default());
        }
    };
    let mut pairing = match Pairing::new(listener, &identity, epoch + PAIRING_LIFETIME) {
        Ok(pairing) => pairing,
        Err(error) => {
            let _ = ready.send(Err(error));
            return Ok(Counts::default());
        }
    };
    let Some(mut key) = pairing.view().key else {
        let _ = ready.send(Err(PairingError::Tls(tls::Error::Time)));
        return Ok(Counts::default());
    };
    let sent = ready.send(Ok(key));
    key.fill(0);
    if sent.is_err() {
        return Ok(Counts::default());
    }
    receive(&mut pairing, shared, epoch)
}

fn milliseconds(epoch: Instant, now: Instant) -> u32 {
    now.saturating_duration_since(epoch)
        .as_millis()
        .min(u128::from(u32::MAX)) as u32
}

// One request, one matching motion command. Its deadline starts when the
// controller's peer owner issues the request, not when buffered bytes arrive.
struct Request {
    sequence: [u8; 4],
    sent: usize,
    reply: [u8; 5],
    received: usize,
    deadline: Instant,
    stamp: u32,
}

impl Request {
    fn new(sequence: u32, now: Instant, stamp: u32) -> Self {
        Self {
            sequence: sequence.to_be_bytes(),
            sent: 0,
            reply: [0; 5],
            received: 0,
            deadline: now + LEASE,
            stamp,
        }
    }

    fn progress(
        &mut self,
        stream: &mut (impl Read + Write),
        now: Instant,
    ) -> io::Result<Option<u32>> {
        if now >= self.deadline {
            return Err(io::ErrorKind::TimedOut.into());
        }
        if self.sent < self.sequence.len() {
            match stream.write(&self.sequence[self.sent..]) {
                Ok(0) => return Err(io::ErrorKind::WriteZero.into()),
                Ok(count) => {
                    self.sent += count;
                    // Keep handshake/transport progression bounded per turn.
                    return Ok(None);
                }
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => return Ok(None),
                Err(error) => return Err(error),
            }
        }
        match stream.flush() {
            Ok(()) => {}
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => return Ok(None),
            Err(error) => return Err(error),
        }
        match stream.read(&mut self.reply[self.received..]) {
            Ok(0) => return Err(io::ErrorKind::UnexpectedEof.into()),
            Ok(count) => self.received += count,
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => return Ok(None),
            Err(error) => return Err(error),
        }
        if self.received != self.reply.len() {
            return Ok(None);
        }
        if Instant::now().max(now) >= self.deadline {
            return Err(io::ErrorKind::TimedOut.into());
        }
        if self.reply[..4] != self.sequence || self.reply[4] > 4 {
            return Err(io::ErrorKind::InvalidData.into());
        }
        Ok(Some(self.stamp << 3 | u32::from(self.reply[4])))
    }
}

fn receive<L: Listener>(
    pairing: &mut Pairing<'_, L>,
    shared: &Shared,
    epoch: Instant,
) -> io::Result<Counts> {
    let mut counts = Counts::default();
    let mut peer = None;
    let mut request: Option<Request> = None;
    let mut sequence = 0u32;
    let mut next_request = epoch;
    while !shared.stop.load(Ordering::Acquire) {
        let now = Instant::now();
        pairing.take_ready();
        if pairing.poll(now).is_err() {
            shared.command.store(0, Ordering::Release);
            counts.retired += 1;
        }
        let authenticated = pairing.authenticated_peer();
        if peer != authenticated {
            shared.command.store(0, Ordering::Release);
            request = None;
            next_request = now;
            peer = authenticated;
            if peer.is_some() {
                counts.connections += 1;
            }
        }
        if let Some(connection) = pairing.connection_mut() {
            let now = Instant::now();
            if request.is_none() && now >= next_request {
                sequence = sequence.checked_add(1).ok_or(io::ErrorKind::Other)?;
                request = Some(Request::new(sequence, now, milliseconds(epoch, now)));
                next_request = now + REQUEST_INTERVAL;
            }
            if let Some(pending) = request.as_mut() {
                match pending.progress(connection, now) {
                    Ok(Some(command))
                        if pairing.authenticated_peer() == peer
                            && peer.is_some()
                            && Instant::now() < pairing.expires() =>
                    {
                        shared.command.store(command, Ordering::Release);
                        counts.received += 1;
                        request = None;
                    }
                    Ok(None) => {}
                    failure => {
                        shared.command.store(0, Ordering::Release);
                        if matches!(failure, Err(error) if error.kind() == io::ErrorKind::InvalidData)
                        {
                            counts.invalid += 1;
                        }
                        counts.retired += 1;
                        pairing.retire();
                        request = None;
                    }
                }
            }
        }
        if pairing.expire(Instant::now()) {
            break;
        }
        let poll = Instant::now() + POLL_INTERVAL;
        let wake = if pairing.active() {
            poll
        } else {
            pairing.idle_retry_at().unwrap_or(pairing.expires())
        };
        // The owner keeps active TLS/legacy GATT turns bounded. On idle
        // links, retained readiness or the expiry deadline wakes this task.
        let current = Instant::now();
        let wake = if wake <= current { poll } else { wake };
        thread::park_timeout(
            wake.min(pairing.expires())
                .saturating_duration_since(current),
        );
    }
    Ok(counts)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    struct Pipe {
        input: Cursor<Vec<u8>>,
        output: Vec<u8>,
    }

    impl Read for Pipe {
        fn read(&mut self, bytes: &mut [u8]) -> io::Result<usize> {
            self.input.read(&mut bytes[..1])
        }
    }

    impl Write for Pipe {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            self.output.push(bytes[0]);
            Ok(1)
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    #[test]
    fn command_requires_current_challenge_and_original_deadline() {
        let now = Instant::now();
        for (reply, expired, accepted) in [
            ([0, 0, 0, 7, 2], false, true),
            ([0, 0, 0, 6, 2], false, false),
            ([0, 0, 0, 7, 5], false, false),
            ([0, 0, 0, 7, 2], true, false),
        ] {
            let mut request = Request::new(7, now, 25);
            let mut pipe = Pipe {
                input: Cursor::new(reply.to_vec()),
                output: Vec::new(),
            };
            let mut result = Ok(None);
            for _ in 0..10 {
                let at = if expired { now + LEASE } else { now };
                result = request.progress(&mut pipe, at);
                if !matches!(result, Ok(None)) {
                    break;
                }
            }
            if accepted {
                assert_eq!(result.unwrap(), Some(25 << 3 | 2));
                assert_eq!(pipe.output, 7u32.to_be_bytes());
            } else {
                assert!(result.is_err());
                if expired {
                    assert!(pipe.output.is_empty());
                }
            }
        }
    }

    #[test]
    fn virtual_controller_returns_to_neutral_after_expiry_and_retirement() {
        let mut commands = Commands {
            shared: Arc::new(Shared::default()),
            epoch: Instant::now(),
            task: None,
            key: None,
            applied: [0; 5],
            expired: 0,
        };
        commands.shared.command.store(2, Ordering::Release);
        assert_eq!(commands.velocity(), [0.25, 0.0, 0.5]);
        commands.epoch = Instant::now().checked_sub(LEASE).unwrap();
        assert_eq!(commands.velocity(), [0.0; 3]);
        assert_eq!(commands.expired, 1);
        assert_eq!(commands.shared.command.load(Ordering::Acquire), 0);
        commands.epoch = Instant::now();
        commands.shared.command.store(1, Ordering::Release);
        assert_eq!(commands.velocity(), [0.25, 0.0, 0.0]);
        commands.shared.command.store(0, Ordering::Release);
        assert_eq!(commands.velocity(), [0.0; 3]);
        commands.epoch = Instant::now().checked_sub(PAIRING_LIFETIME).unwrap();
        let stamp = milliseconds(commands.epoch, Instant::now());
        commands
            .shared
            .command
            .store(stamp << 3 | 2, Ordering::Release);
        assert_eq!(commands.velocity(), [0.0; 3]);
    }

    // Run the production pairing and command owner over a loopback byte
    // transport. The independent OpenSSL PSK client never bypasses TLS.
    #[test]
    fn native_tls_peer_must_authenticate_and_answer_current_challenges() {
        use connectivity::ble::Link;
        use std::net::{Shutdown, TcpListener, TcpStream};
        use std::process::{Command, Stdio};

        if !tls::Identity::SUPPORTS_PAIRING {
            return;
        }

        struct Socket(TcpStream);
        impl Read for Socket {
            fn read(&mut self, bytes: &mut [u8]) -> io::Result<usize> {
                self.0.read(bytes)
            }
        }
        impl Write for Socket {
            fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
                self.0.write(bytes)
            }
            fn flush(&mut self) -> io::Result<()> {
                self.0.flush()
            }
        }
        impl Link for Socket {
            fn abort(&mut self) {
                let _ = self.0.shutdown(Shutdown::Both);
            }
        }
        struct LocalListener(TcpListener);
        impl Listener for LocalListener {
            type Transport = Socket;
            fn accept(&mut self) -> Result<Option<Socket>, ble::PeripheralError> {
                match self.0.accept() {
                    Ok((socket, _)) => {
                        socket
                            .set_nonblocking(true)
                            .map_err(|_| ble::PeripheralError::Io)?;
                        Ok(Some(Socket(socket)))
                    }
                    Err(error) if error.kind() == io::ErrorKind::WouldBlock => Ok(None),
                    Err(_) => Err(ble::PeripheralError::Io),
                }
            }
            fn idle_retry_at(&self) -> Option<Instant> {
                Some(Instant::now() + POLL_INTERVAL)
            }
        }

        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        listener.set_nonblocking(true).unwrap();
        let shared = Arc::new(Shared::default());
        let owner = Arc::clone(&shared);
        let (key_send, key_receive) = mpsc::sync_channel(1);
        let worker = thread::spawn(move || {
            let mut identity = tls::open().unwrap();
            identity.reserve_connection_buffers(1).unwrap();
            let epoch = Instant::now();
            let mut pairing = Pairing::new(
                LocalListener(listener),
                &identity,
                epoch + Duration::from_secs(15),
            )
            .unwrap();
            let mut key = pairing.view().key.unwrap();
            key_send.send(key).unwrap();
            key.fill(0);
            receive(&mut pairing, &owner, epoch)
        });

        let program = r#"
import socket, ssl, sys, time
key = sys.stdin.buffer.read(32)
port = int(sys.argv[1])
def connect(secret):
    ctx = ssl.SSLContext(ssl.PROTOCOL_TLS_CLIENT)
    ctx.check_hostname = False
    ctx.verify_mode = ssl.CERT_NONE
    ctx.minimum_version = ctx.maximum_version = ssl.TLSVersion.TLSv1_2
    ctx.set_ciphers('PSK-AES128-GCM-SHA256')
    ctx.set_psk_client_callback(lambda _: ('nxrs-tracker-v1', secret))
    return ctx.wrap_socket(socket.create_connection(('127.0.0.1', port), timeout=3), server_hostname=None)
def challenge(conn):
    data = bytearray()
    while len(data) < 4:
        chunk = conn.recv(4-len(data))
        if not chunk:
            raise EOFError('command session ended')
        data.extend(chunk)
    return bytes(data)
try:
    with connect(bytes([key[0] ^ 1]) + key[1:]):
        raise RuntimeError('wrong key authenticated')
except ssl.SSLError:
    pass
with connect(key) as conn:
    old = challenge(conn)
    conn.sendall(old + b'\x02')
    time.sleep(.5)
with connect(key) as conn:
    assert challenge(conn) != old
    conn.sendall(old + b'\x04')
    time.sleep(.2)
with connect(key) as conn:
    conn.sendall(challenge(conn) + b'\x01')
    time.sleep(.12)
"#;
        let outcome = (|| -> Result<[bool; 5], Box<dyn std::error::Error>> {
            let mut key = key_receive.recv_timeout(Duration::from_secs(5))?;
            let mut child = Command::new("python3")
                .args(["-c", program, &port.to_string()])
                .stdin(Stdio::piped())
                .stdout(Stdio::null())
                .spawn()?;
            let sent = child.stdin.take().unwrap().write_all(&key);
            key.fill(0);
            sent?;
            let deadline = Instant::now() + Duration::from_secs(10);
            let mut seen = [false; 5];
            loop {
                let code = (shared.command.load(Ordering::Acquire) & 7) as usize;
                seen[code] = true;
                if let Some(status) = child.try_wait()? {
                    if !status.success() {
                        return Err(io::Error::other("PSK client test failed").into());
                    }
                    break;
                }
                if Instant::now() >= deadline {
                    child.kill()?;
                    child.wait()?;
                    return Err(io::Error::from(io::ErrorKind::TimedOut).into());
                }
                thread::sleep(Duration::from_millis(2));
            }
            Ok(seen)
        })();
        shared.stop.store(true, Ordering::Release);
        worker.thread().unpark();
        let counts = worker.join().unwrap().unwrap();
        let seen = outcome.unwrap();
        assert!(
            seen[1] && seen[2] && !seen[4],
            "only current authenticated commands are allowed"
        );
        assert_eq!(counts.received, 2);
        assert!(counts.invalid >= 1);
        assert!(counts.retired >= 2);
    }
}
