use ble::peripheral::{self, Link, Listener};
use ble::Uuid;
use std::io::{self, Read, Write};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{mpsc, Arc};
use std::thread::{self, JoinHandle};
use std::time::Instant;

const fn uuid(id: u8) -> Uuid {
    Uuid([
        0x4e, 0x58, 0x52, 0x53, 0x0d, 0x55, 0x40, 0x00, 0x80, 0, 0, 0, 0, 0, 0, id,
    ])
}

const STAMP_MASK: u32 = u32::MAX >> 3;
const LEASE_MS: u32 = 250;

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
}

pub(crate) struct Commands {
    shared: Arc<Shared>,
    epoch: Instant,
    task: Option<JoinHandle<io::Result<Counts>>>,
    applied: [u32; 5],
    expired: u32,
}

impl Commands {
    pub(crate) fn start() -> Result<Self, ble::Error> {
        let shared = Arc::new(Shared::default());
        let epoch = Instant::now();
        let (ready, opened) = mpsc::sync_channel(1);
        let own = Arc::clone(&shared);
        let task = thread::Builder::new()
            .name("ble-command".into())
            .stack_size(6144)
            .spawn(move || {
                let listener = execution::configure_current(execution::Priority::Background)
                    .map_err(|_| ble::Error::Unavailable)
                    .and_then(|()| peripheral::open(uuid(1), uuid(2), uuid(3)));
                match listener {
                    Ok(mut listener) => {
                        if ready.send(Ok(())).is_ok() {
                            let result = receive(&mut listener, &own, epoch);
                            own.command.store(0, Ordering::Release);
                            return result;
                        }
                    }
                    Err(error) => {
                        let _ = ready.send(Err(error));
                    }
                }
                Ok(Counts::default())
            })
            .map_err(|_| ble::Error::Unavailable)?;
        let commands = Self {
            shared,
            epoch,
            task: Some(task),
            applied: [0; 5],
            expired: 0,
        };
        opened
            .recv()
            .map_err(|_| ble::Error::Io)?
            .map(|()| commands)
    }

    pub(crate) fn velocity(&mut self) -> [f32; 3] {
        let stamp = self.shared.command.load(Ordering::Acquire);
        let elapsed = milliseconds(self.epoch).wrapping_sub(stamp >> 3) & STAMP_MASK;
        if stamp & 7 != 0
            && elapsed >= LEASE_MS
            && self
                .shared
                .command
                .compare_exchange(stamp, 0, Ordering::AcqRel, Ordering::Acquire)
                .is_ok()
        {
            self.expired += 1;
        }
        let code = if elapsed < LEASE_MS { stamp & 7 } else { 0 };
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
            "MICRODUCK_BLE links={} writes={} invalid={} stopped_ticks={} forward_ticks={} left_ticks={} reverse_ticks={} right_ticks={} expired_commands={}",
            counts.connections, counts.received, counts.invalid,
            self.applied[0], self.applied[1], self.applied[2], self.applied[3], self.applied[4], self.expired,
        )
    }

    fn stop(&mut self) -> io::Result<Counts> {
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

fn milliseconds(epoch: Instant) -> u32 {
    epoch.elapsed().as_millis() as u32 & STAMP_MASK
}

fn receive(listener: &mut impl Listener, shared: &Shared, epoch: Instant) -> io::Result<Counts> {
    let mut counts = Counts::default();
    let mut link = None;
    while !shared.stop.load(Ordering::Acquire) {
        listener.take_ready();
        if link.is_none() {
            match listener.accept() {
                Ok(Some(transport)) => {
                    counts.connections += 1;
                    link = Some(transport);
                }
                Ok(None) => {}
                Err(_) => return Err(io::ErrorKind::ConnectionAborted.into()),
            }
        }
        if let Some(transport) = link.as_mut() {
            let mut bytes = [0; 64];
            match transport.read(&mut bytes) {
                Ok(0) => {
                    shared.command.store(0, Ordering::Release);
                    link = None;
                    continue;
                }
                Ok(count) if count == bytes.len() => {
                    // Drop a backlog rather than renew unknown-age commands.
                    shared.command.store(0, Ordering::Release);
                    transport.abort();
                    link = None;
                    continue;
                }
                Ok(count) => {
                    let valid = bytes[..count].iter().filter(|&&byte| byte <= 4).count() as u32;
                    counts.received += valid;
                    counts.invalid += count as u32 - valid;
                    if let Some(&byte) = bytes[..count].last() {
                        let command = if byte <= 4 {
                            milliseconds(epoch) << 3 | u32::from(byte)
                        } else {
                            0
                        };
                        shared.command.store(command, Ordering::Release);
                    }
                }
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => {}
                Err(error) if error.kind() == io::ErrorKind::NotConnected => {
                    shared.command.store(0, Ordering::Release);
                    link = None;
                    continue;
                }
                Err(error) => return Err(error),
            }
        }
        match listener.idle_retry_at() {
            Some(deadline) => {
                thread::park_timeout(deadline.saturating_duration_since(Instant::now()))
            }
            None => thread::park(),
        }
    }
    Ok(counts)
}
