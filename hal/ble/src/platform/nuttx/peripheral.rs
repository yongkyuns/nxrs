use crate::peripheral::{Link, Listener, Service, Wake};
use crate::{Error, Uuid};
use std::collections::VecDeque;
use std::io::{self, Read, Write};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU8, Ordering};
use std::sync::{Mutex, MutexGuard};
use std::time::{Duration, Instant};

#[path = "ffi/peripheral.rs"]
mod ffi;
#[cfg(feature = "probe")]
#[path = "peripheral_probe.rs"]
mod probe;
#[cfg(not(feature = "probe"))]
#[path = "peripheral_probe_disabled.rs"]
mod probe;

const CAPACITY: usize = 2048;
const LEGACY_CHUNK: usize = 20;
const STREAM_CHUNK: usize = 244;
const OFFSET_BYTES: usize = 4;
const REPLAY_AFTER: Duration = Duration::from_millis(180);
const PROGRESS_TIMEOUT: Duration = Duration::from_secs(3);
// Keep the per-poll ceiling high enough to drain a replay backlog even on a
// controller that can carry only 16 ciphertext bytes per ACL packet.
const NOTIFY_BURST: usize = 16;
const HANDLE_MASK: u32 = 0x0fff;
const CONNECTED: u32 = 1 << 12;
const RETIRED: u32 = 1 << 13;
const GENERATION: u32 = 1 << 14;
const UNSELECTED: u8 = 0;
const LEGACY: u8 = 1;
const NOTIFICATIONS: u8 = 2;
const MODE_CONFLICT: u8 = 3;
// The HCI worker selects the wire mode once per connection. The listener
// also reads it to service notifications from its existing owner task.
static MODE: AtomicU8 = AtomicU8::new(UNSELECTED);
static OPEN: AtomicBool = AtomicBool::new(false);
static READY: AtomicBool = AtomicBool::new(false);
static OWNER: Mutex<Option<Wake>> = Mutex::new(None);
static REGISTERED: Mutex<Option<(Service, Option<Service>)>> = Mutex::new(None);
// One atomic tracks the HCI handle, its generation and the link state.
static STAMP: AtomicU32 = AtomicU32::new(0);
static ACKNOWLEDGED: AtomicU32 = AtomicU32::new(0);
static INPUT: Mutex<Input> = Mutex::new(Input {
    queue: Queue::new(),
    next: 0,
});
static OUTPUT: Mutex<Output> = Mutex::new(Output {
    queue: Queue::new(),
    offset: 0,
    next: 0,
    sent: 0,
    replay_at: None,
    progress_deadline: None,
    repair: None,
    probe: probe::Tx::new(),
});

fn signal_ready() {
    // GATT callbacks and transmit-capacity notifications run in task context.
    if OPEN.load(Ordering::Acquire) && !READY.swap(true, Ordering::AcqRel) {
        if let Some(owner) = OWNER.lock().unwrap().as_ref() {
            match owner {
                Wake::Thread(thread) => thread.unpark(),
                Wake::Callback(wake) => wake(),
            }
        }
    }
}

struct Queue {
    stamp: u32,
    bytes: VecDeque<u8>,
}

impl Queue {
    const fn new() -> Self {
        Self {
            stamp: 0,
            bytes: VecDeque::new(),
        }
    }

    fn select(&mut self, stamp: u32) -> bool {
        if self.stamp == stamp {
            return false;
        }
        self.stamp = stamp;
        self.bytes.clear();
        true
    }
}

struct Input {
    queue: Queue,
    next: u32,
}

struct Output {
    queue: Queue,
    offset: u32,
    next: usize,
    sent: usize,
    replay_at: Option<Instant>,
    progress_deadline: Option<Instant>,
    repair: Option<usize>,
    probe: probe::Tx,
}

impl Output {
    fn acknowledge(&mut self, offset: u32, now: Instant) -> io::Result<()> {
        let count = offset.wrapping_sub(self.offset);
        if count == 0 || count > i32::MAX as u32 {
            return Ok(());
        }
        let count = count as usize;
        if count > self.sent {
            return Err(io::ErrorKind::InvalidData.into());
        }
        self.queue.bytes.drain(..count);
        self.probe.acknowledged(count);
        self.offset = offset;
        self.sent -= count;
        self.next = self.next.saturating_sub(count);
        if let Some(repair) = self.repair {
            self.repair = repair
                .checked_sub(count)
                .filter(|&remaining| remaining != 0);
            if count == repair {
                // The ACK covered just the repair. Retry the tail for peers
                // that discarded it or have another gap immediately after it.
                self.next = 0;
            }
        }
        self.replay_at = (self.sent != 0).then_some(now + REPLAY_AFTER);
        self.progress_deadline = (!self.queue.bytes.is_empty()).then_some(now + PROGRESS_TIMEOUT);
        Ok(())
    }

    // Only forward cumulative acknowledgments renew a pending stream.
    // Replays and controller admission alone cannot prove delivery.
    fn check_progress(&mut self, now: Instant) -> io::Result<()> {
        if self.queue.bytes.is_empty() {
            self.progress_deadline = None;
        } else if now >= *self.progress_deadline.get_or_insert(now + PROGRESS_TIMEOUT) {
            return Err(io::ErrorKind::TimedOut.into());
        }
        Ok(())
    }

    fn notify(&self, peer: &ffi::Peer, start: usize, end: usize) -> io::Result<(usize, u8)> {
        let mut bytes = [0; STREAM_CHUNK];
        let offset = self.offset.wrapping_add(start as u32);
        bytes[..OFFSET_BYTES].copy_from_slice(&offset.to_le_bytes());
        let len = (STREAM_CHUNK - OFFSET_BYTES).min(end - start);
        for (out, value) in bytes[OFFSET_BYTES..OFFSET_BYTES + len]
            .iter_mut()
            .zip(self.queue.bytes.iter().skip(start))
        {
            *out = *value;
        }
        match peer.notify(&bytes[..OFFSET_BYTES + len])? {
            (0, blocked) => Ok((0, blocked)),
            (sent, blocked) if sent > OFFSET_BYTES => Ok((sent - OFFSET_BYTES, blocked)),
            _ => Err(io::ErrorKind::InvalidData.into()),
        }
    }
}

fn validate(stamp: u32) -> io::Result<()> {
    if !OPEN.load(Ordering::Acquire)
        || stamp & (CONNECTED | RETIRED) != CONNECTED
        || stamp != STAMP.load(Ordering::Acquire)
    {
        return Err(io::ErrorKind::NotConnected.into());
    }
    Ok(())
}

fn input(stamp: u32) -> io::Result<MutexGuard<'static, Input>> {
    // ATT writes run on NuttX's HCI receive worker. This lock protects only
    // bounded byte copies and is never held across an SDK call or I/O.
    let mut queue = INPUT.lock().map_err(|_| io::ErrorKind::BrokenPipe)?;
    validate(stamp)?;
    if queue.queue.select(stamp) {
        queue.next = 0;
    }
    Ok(queue)
}

fn output(stamp: u32) -> io::Result<MutexGuard<'static, Output>> {
    let mut output = OUTPUT.try_lock().map_err(|error| match error {
        std::sync::TryLockError::WouldBlock => io::ErrorKind::WouldBlock,
        std::sync::TryLockError::Poisoned(_) => io::ErrorKind::BrokenPipe,
    })?;
    validate(stamp)?;
    if output.queue.select(stamp) {
        output.offset = 0;
        output.next = 0;
        output.sent = 0;
        output.replay_at = None;
        output.progress_deadline = None;
        output.repair = None;
        output.probe = probe::Tx::new();
    }
    Ok(output)
}

fn pop(queue: &mut VecDeque<u8>, bytes: &mut [u8]) -> usize {
    let count = bytes.len().min(queue.len());
    for (destination, source) in bytes.iter_mut().zip(queue.drain(..count)) {
        *destination = source;
    }
    count
}

#[no_mangle]
extern "C" fn peripheral_connection_rust(connected: bool, handle: u16) {
    // The host delivers connection callbacks in order on its HCI worker.
    let stamp = STAMP.load(Ordering::Relaxed);
    if connected {
        MODE.store(UNSELECTED, Ordering::Release);
        ACKNOWLEDGED.store(0, Ordering::Relaxed);
        let generation = (stamp & !(GENERATION - 1)).wrapping_add(GENERATION);
        STAMP.store(
            generation | CONNECTED | (u32::from(handle) & HANDLE_MASK),
            Ordering::Release,
        );
    } else {
        STAMP.fetch_and(!(CONNECTED | RETIRED), Ordering::Release);
    }
    signal_ready();
}

#[no_mangle]
extern "C" fn peripheral_admission_retired_rust() {
    // A rejected controller link stopped advertising without exposing a transport.
    if OPEN.load(Ordering::Acquire)
        && STAMP
            .fetch_update(Ordering::Release, Ordering::Relaxed, |stamp| {
                (stamp & CONNECTED == 0)
                    .then(|| (stamp & !(GENERATION - 1)).wrapping_add(GENERATION))
            })
            .is_ok()
    {
        signal_ready();
    }
}

fn disconnect(stamp: u32) {
    if stamp & CONNECTED == 0 {
        return;
    }
    let handle = (stamp & HANDLE_MASK) as u16;
    if let Some(peer) = ffi::Peer::lookup(handle) {
        // Recheck after taking a native reference. That reference prevents
        // the host from reusing the connection object during the request.
        if STAMP.load(Ordering::Acquire) == stamp {
            peer.disconnect();
        }
    }
}

#[no_mangle]
extern "C" fn peripheral_notify_rust(enabled: bool) {
    let stamp = STAMP.load(Ordering::Acquire);
    if validate(stamp).is_err() {
        return;
    }
    match (MODE.load(Ordering::Relaxed), enabled) {
        (UNSELECTED, true) => MODE.store(NOTIFICATIONS, Ordering::Release),
        (LEGACY, true) | (NOTIFICATIONS, false) => {
            // Switching framing after selecting a mode cannot preserve the
            // stream's byte offsets. Retire it and negotiate on a new link.
            MODE.store(MODE_CONFLICT, Ordering::Release);
            let _ =
                STAMP.compare_exchange(stamp, stamp | RETIRED, Ordering::AcqRel, Ordering::Acquire);
        }
        _ => (),
    }
    signal_ready();
}

#[no_mangle]
extern "C" fn peripheral_tx_ready_rust(handle: u16) {
    let stamp = STAMP.load(Ordering::Acquire);
    if stamp & (CONNECTED | RETIRED | HANDLE_MASK) == CONNECTED | u32::from(handle) {
        signal_ready();
    }
}

#[no_mangle]
extern "C" fn peripheral_notifications_rust() -> bool {
    MODE.load(Ordering::Acquire) == NOTIFICATIONS
        && STAMP.load(Ordering::Acquire) & (CONNECTED | RETIRED) == CONNECTED
}

#[no_mangle]
unsafe extern "C" fn peripheral_read_rust(destination: *mut u8, count: u8) -> i32 {
    let mode = MODE.load(Ordering::Relaxed);
    if count == 0 || mode == NOTIFICATIONS {
        return 0;
    }
    let mut data = match output(STAMP.load(Ordering::Acquire)) {
        Ok(data) => data,
        // An empty reply lets the central poll again without consuming bytes
        // or treating a preempted publisher as a broken connection.
        Err(error) if error.kind() == io::ErrorKind::WouldBlock => return 0,
        Err(_) => return -1,
    };
    // The GATT SDK owns count writable bytes until this callback returns.
    let bytes = unsafe {
        std::slice::from_raw_parts_mut(destination, usize::from(count).min(LEGACY_CHUNK))
    };
    let count = pop(&mut data.queue.bytes, bytes);
    if count != 0 && mode == UNSELECTED {
        MODE.store(LEGACY, Ordering::Release);
    }
    count as i32
}

#[no_mangle]
unsafe extern "C" fn peripheral_write_rust(source: *const u8, count: u8, framed: bool) -> i32 {
    let count = usize::from(count);
    let limit = if framed { STREAM_CHUNK } else { LEGACY_CHUNK };
    if count == 0 || count > limit {
        return -1;
    }
    let stamp = STAMP.load(Ordering::Acquire);
    let mode = MODE.load(Ordering::Relaxed);
    if framed != (mode == NOTIFICATIONS) {
        return -1;
    }
    // SDK storage is valid for this synchronous callback only.
    let mut bytes = unsafe { std::slice::from_raw_parts(source, count) };
    let mut position = None;
    if framed {
        if validate(stamp).is_err() {
            return -1;
        }
        match bytes {
            [0, rest @ ..] if !rest.is_empty() => bytes = rest,
            [1, a, b, c, d] => {
                let offset = u32::from_le_bytes([*a, *b, *c, *d]);
                probe::ack_received();
                if ACKNOWLEDGED.swap(offset, Ordering::AcqRel) != offset {
                    signal_ready();
                }
                return count as i32;
            }
            [3, a, b, c, d, rest @ ..] if !rest.is_empty() => {
                position = Some(u32::from_le_bytes([*a, *b, *c, *d]));
                bytes = rest;
            }
            // The two probes test the direct ATT size without enqueuing bytes.
            [2 | 4, padding @ ..]
                if count > LEGACY_CHUNK && padding.iter().all(|byte| *byte == 0) =>
            {
                return count as i32;
            }
            _ => return -1,
        }
    }
    let Ok(mut data) = input(stamp) else {
        return -1;
    };
    if let Some(position) = position {
        let preceding = data.next.wrapping_sub(position);
        if preceding != 0 {
            // Reject gaps and partial overlaps. A replayed window always
            // uses the original packet boundaries.
            return if preceding <= i32::MAX as u32 && preceding >= bytes.len() as u32 {
                count as i32
            } else {
                -1
            };
        }
    }
    if bytes.len() > CAPACITY - data.queue.bytes.len() {
        return -1;
    }
    data.queue.bytes.extend(bytes);
    if mode == UNSELECTED {
        MODE.store(LEGACY, Ordering::Release);
    }
    if position.is_some() {
        data.next = data.next.wrapping_add(bytes.len() as u32);
    }
    drop(data);
    signal_ready();
    count as i32
}

struct Peripheral {
    closed: bool,
    accepted: u32,
    advertised: u32,
    retry_advertise: Instant,
    timing_stamp: u32,
    observed_interval: u16,
    notification_payload_bytes: usize,
}

pub(crate) fn open_peripheral(
    legacy: Service,
    notifications: Option<Service>,
    wake: Wake,
) -> Result<impl Listener, Error> {
    if unsafe { ffi::peripheral_max_connections } != 1 {
        return Err(Error::Unsupported);
    }
    let uuids = |service: Service| [service.uuid, service.ingress, service.egress];
    let mut ids = [Uuid([0; 16]); 6];
    ids[..3].copy_from_slice(&uuids(legacy));
    let count = if let Some(service) = notifications {
        ids[3..].copy_from_slice(&uuids(service));
        6
    } else {
        3
    };
    for (index, uuid) in ids[..count].iter().enumerate() {
        if ids[..index].contains(uuid) {
            return Err(Error::InvalidValue);
        }
    }
    let mut registered = REGISTERED.try_lock().map_err(|_| Error::Busy)?;
    let stamp = STAMP.load(Ordering::Acquire);
    if OPEN.load(Ordering::Acquire)
        || stamp & CONNECTED != 0
        || unsafe { ffi::bt_conn_admission_pending() }
    {
        return Err(Error::Busy);
    }
    match *registered {
        Some(prior) if prior != (legacy, notifications) => return Err(Error::Unsupported),
        Some(_) => {}
        None => {
            // The registration and its callbacks have board lifetime. Reserve
            // both queue buffers once and reuse them across peripheral opens.
            INPUT
                .lock()
                .map_err(|_| Error::Io)?
                .queue
                .bytes
                .try_reserve_exact(CAPACITY)
                .map_err(|_| Error::Io)?;
            OUTPUT
                .lock()
                .map_err(|_| Error::Io)?
                .queue
                .bytes
                .try_reserve_exact(CAPACITY)
                .map_err(|_| Error::Io)?;
            let little_endian = ids.map(|Uuid(mut bytes)| {
                bytes.reverse();
                bytes
            });
            // The registration copies UUIDs into the SDK's static GATT table.
            unsafe {
                ffi::peripheral_register(little_endian.as_ptr().cast(), notifications.is_some())
            };
            *registered = Some((legacy, notifications));
        }
    }
    *OWNER.lock().unwrap() = Some(wake);
    READY.store(false, Ordering::Relaxed);
    OPEN.store(true, Ordering::Release);
    if unsafe { ffi::peripheral_start() } != 0 {
        OPEN.store(false, Ordering::Release);
        let retired = OWNER.lock().unwrap().take();
        drop(retired);
        return Err(Error::Io);
    }
    Ok(Peripheral {
        closed: false,
        accepted: 0,
        advertised: stamp,
        retry_advertise: Instant::now(),
        timing_stamp: 0,
        observed_interval: 0,
        notification_payload_bytes: 0,
    })
}

impl Listener for Peripheral {
    type Transport = Transport;

    fn shutdown(&mut self, deadline: Instant) -> Result<(), Error> {
        if self.closed {
            return Ok(());
        }
        let _registration = REGISTERED.lock().map_err(|_| Error::Io)?;
        // The HCI worker confirms advertising stop synchronously. Keep the
        // registered wake alive through native disconnect completion.
        if unsafe { ffi::peripheral_stop() } != 0 {
            return Err(Error::Io);
        }
        disconnect(STAMP.load(Ordering::Acquire));
        while STAMP.load(Ordering::Acquire) & CONNECTED != 0
            || unsafe { ffi::bt_conn_admission_pending() }
        {
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return Err(Error::Timeout);
            }
            std::thread::park_timeout(remaining.min(Duration::from_millis(15)));
        }
        OPEN.store(false, Ordering::Release);
        let retired = OWNER.lock().map_err(|_| Error::Io)?.take();
        self.closed = true;
        drop(retired);
        Ok(())
    }

    fn notifying(&self) -> bool {
        !self.closed && peripheral_notifications_rust()
    }

    fn notification_payload_capacity(&self) -> Option<usize> {
        (self.timing_stamp == STAMP.load(Ordering::Acquire)
            && self.notifying()
            && self.notification_payload_bytes != 0)
            .then_some(self.notification_payload_bytes)
    }

    fn take_ready(&self) -> bool {
        !self.closed && READY.swap(false, Ordering::AcqRel)
    }

    fn idle_retry_at(&self) -> Option<Instant> {
        if self.closed {
            return None;
        }
        let stamp = STAMP.load(Ordering::Acquire);
        let restarting = stamp & CONNECTED == 0 && stamp != self.advertised;
        (restarting || stamp & (CONNECTED | RETIRED) == (CONNECTED | RETIRED))
            .then_some(self.retry_advertise)
    }

    fn notification_retry_at(&self, poll: Instant) -> Option<Instant> {
        if self.closed {
            return None;
        }
        let stamp = STAMP.load(Ordering::Acquire);
        let Ok(output) = output(stamp) else {
            return Some(poll);
        };
        let retry = if output.repair.is_none() && output.next < output.queue.bytes.len() {
            Some(output.replay_at.map_or(poll, |replay| replay.min(poll)))
        } else {
            output.replay_at
        };
        retry.into_iter().chain(output.progress_deadline).min()
    }

    fn service(&mut self) -> io::Result<()> {
        if self.closed {
            return Err(io::ErrorKind::NotConnected.into());
        }
        let stamp = STAMP.load(Ordering::Acquire);
        let mode = MODE.load(Ordering::Acquire);
        if mode == MODE_CONFLICT && self.accepted == ((stamp & !RETIRED) | CONNECTED) {
            // Report the conflict once, even if the central already left.
            // An idle authenticated owner may have no more byte I/O pending.
            self.accepted |= RETIRED;
            return Err(io::ErrorKind::NotConnected.into());
        }
        // Let accept() retire a failed link even if its notification
        // subscription is still enabled.
        if stamp & (CONNECTED | RETIRED) != CONNECTED || mode != NOTIFICATIONS {
            return Ok(());
        }
        let Some(peer) = ffi::Peer::lookup((stamp & HANDLE_MASK) as u16) else {
            return Ok(());
        };
        if STAMP.load(Ordering::Acquire) != stamp {
            return Ok(());
        }
        self.notification_payload_bytes = peer
            .notification_capacity()
            .min(STREAM_CHUNK)
            .saturating_sub(OFFSET_BYTES);
        let interval = peer.interval();
        if self.timing_stamp != stamp {
            self.timing_stamp = stamp;
            self.observed_interval = interval;
            probe::interval(interval);
            // A notification subscription is a streaming link. Request a
            // 15 ms interval once, allowing the central to select its timing.
            // Keep the session usable if the controller rejects the request.
            if interval > 12 {
                let status = peer.request_interval(12, 12, 0, 400);
                probe::interval_request(status);
            }
        } else if self.observed_interval != interval {
            self.observed_interval = interval;
            probe::interval(interval);
        }
        let mut output = match output(stamp) {
            Ok(output) => output,
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => return Ok(()),
            Err(error) => return Err(error),
        };
        let now = Instant::now();
        output.acknowledge(ACKNOWLEDGED.load(Ordering::Acquire), now)?;
        if let Err(error) = output.check_progress(now) {
            let queued = output.queue.bytes.len();
            let sent = output.sent;
            drop(output);
            if STAMP
                .compare_exchange(stamp, stamp | RETIRED, Ordering::AcqRel, Ordering::Acquire)
                .is_ok()
            {
                probe::timed_out(&peer, queued, sent);
            }
            return Err(error);
        }
        if output.replay_at.is_some_and(|deadline| now >= deadline) {
            // A queued original has not yet had a chance to reach the phone.
            // Let the native connection drain before retrying the oldest
            // unacknowledged bytes. The active transport poll rechecks it.
            if peer.transmit_idle() {
                let (sent, blocked) = output.notify(&peer, 0, output.sent)?;
                output.probe.notified(sent, true, blocked);
                if sent != 0 {
                    output.repair = Some(sent);
                    output.replay_at = Some(now + REPLAY_AFTER);
                }
            }
        } else if output.repair.is_none() {
            for _ in 0..NOTIFY_BURST {
                if !self.notifying() || output.next == output.queue.bytes.len() {
                    break;
                }
                let (sent, blocked) =
                    output.notify(&peer, output.next, output.queue.bytes.len())?;
                output.probe.notified(sent, false, blocked);
                if sent == 0 {
                    break;
                }
                output.next += sent;
                output.sent = output.sent.max(output.next);
                output.replay_at.get_or_insert(now + REPLAY_AFTER);
            }
        }
        let queued = output.queue.bytes.len();
        let sent = output.sent;
        let repairing = output.repair.is_some();
        let report = output.probe.snapshot(now, queued, sent, repairing);
        drop(output);
        probe::report(report, &peer);
        Ok(())
    }

    fn accept(&mut self) -> Result<Option<Self::Transport>, Error> {
        if self.closed {
            return Err(Error::Unavailable);
        }
        let stamp = STAMP.load(Ordering::Acquire);
        let now = Instant::now();
        if stamp & CONNECTED == 0 {
            // The controller stops legacy advertising on connection. Re-arm
            // from the application task after the host retires that link.
            if stamp != self.advertised && now >= self.retry_advertise {
                self.retry_advertise = now + Duration::from_secs(1);
                if unsafe { ffi::peripheral_start() } != 0 {
                    return Err(Error::Io);
                }
                self.advertised = stamp;
            }
            return Ok(None);
        }
        if stamp & RETIRED != 0 {
            if now >= self.retry_advertise {
                self.retry_advertise = now + Duration::from_secs(1);
                disconnect(stamp);
            }
            return Ok(None);
        }
        if stamp == self.accepted {
            return Ok(None);
        }
        self.accepted = stamp;
        Ok(Some(Transport { stamp }))
    }
}

impl Drop for Peripheral {
    fn drop(&mut self) {
        if self.closed {
            return;
        }
        let retired = {
            // Keep admission closed until the previous native stop has returned.
            // OPEN alone becomes false before that operation can finish.
            let _registration = REGISTERED.lock().unwrap();
            OPEN.store(false, Ordering::Release);
            let retired = OWNER.lock().unwrap().take();
            // Tables and callbacks have static lifetimes across controller reuse.
            unsafe { ffi::peripheral_stop() };
            disconnect(STAMP.load(Ordering::Acquire));
            retired
        };
        drop(retired);
    }
}

struct Transport {
    stamp: u32,
}
impl Read for Transport {
    fn read(&mut self, bytes: &mut [u8]) -> io::Result<usize> {
        if bytes.is_empty() {
            return Ok(0);
        }
        // Keep the HCI callback's wait bounded even for large TLS reads.
        let len = bytes.len().min(4 * LEGACY_CHUNK);
        let count = pop(&mut input(self.stamp)?.queue.bytes, &mut bytes[..len]);
        if count == 0 {
            Err(io::ErrorKind::WouldBlock.into())
        } else {
            Ok(count)
        }
    }
}
impl Write for Transport {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if bytes.is_empty() {
            return Ok(0);
        }
        let mut data = output(self.stamp)?;
        let count = bytes.len().min(CAPACITY - data.queue.bytes.len());
        if count == 0 {
            data.probe.enqueued(0, CAPACITY);
            return Err(io::ErrorKind::WouldBlock.into());
        }
        data.queue.bytes.extend(&bytes[..count]);
        let queued = data.queue.bytes.len();
        data.probe.enqueued(count, queued);
        Ok(count)
    }
    fn flush(&mut self) -> io::Result<()> {
        if output(self.stamp)?.queue.bytes.is_empty() {
            Ok(())
        } else {
            Err(io::ErrorKind::WouldBlock.into())
        }
    }
}
impl Link for Transport {
    fn input_is_empty(&self) -> bool {
        INPUT.try_lock().is_ok_and(|input| {
            validate(self.stamp).is_ok()
                && input.queue.stamp == self.stamp
                && input.queue.bytes.is_empty()
        })
    }

    fn abort(&mut self) {
        let _ = STAMP.compare_exchange(
            self.stamp,
            self.stamp | RETIRED,
            Ordering::AcqRel,
            Ordering::Acquire,
        );
    }
}
impl Drop for Transport {
    fn drop(&mut self) {
        self.abort();
    }
}

#[cfg(test)]
#[path = "../../../tests/fixtures/notification_progress.rs"]
mod progress_tests;
