//! Isolated aiding transaction for the matched language experiment.
//! The C boundary below supplies only scripted I/O and observations.
use std::ffi::{c_char, CStr};
use std::io::{self, Read, Write};

#[repr(C)]
pub struct BenchCase {
    pub id: u32,
    pub product: u32,
    pub horizon: u32,
    pub max_bytes: u32,
    pub acquisition: u32,
    pub busy_polls: u32,
    pub cancel_after_tx: u32,
    pub cache_fault: u32,
    pub fail_allocation: u32,
    pub fresh_error_ms: u32,
    pub fresh_utc_ms: i64,
    pub fresh_observed_us: u64,
    pub format: [u8; 4],
    pub reserved: u32,
    pub cache_path: *const c_char,
    pub temporary_path: *const c_char,
}

#[repr(C)]
pub struct BenchReport {
    pub result: u32,
    pub quarantined: u32,
    pub cache_saved: u32,
    pub state_bytes: u32,
    pub request_started_us: u64,
    pub received_us: u64,
    pub initial_at_us: u64,
    pub initial_transport_us: u64,
}

unsafe extern "C" {
    fn bench_step() -> u64;
    fn bench_source_read(out: *mut u8, length: usize) -> isize;
    fn bench_request_write(bytes: *const u8, length: usize) -> isize;
    fn bench_request_flush() -> i32;
    fn bench_uart_write(bytes: *const u8, length: usize) -> isize;
    fn bench_errno() -> i32;
    fn bench_payload_acquired(length: usize);
    fn bench_payload_released(length: usize);
    fn bench_observe();
}

#[derive(Clone, Copy)]
#[repr(u32)]
enum Failure {
    Invalid = 1,
    Unsupported = 2,
    Expired = 3,
    Unavailable = 4,
    Io = 5,
    Cancelled = 6,
    Timeout = 7,
    NoMemory = 8,
}
type Result<T> = std::result::Result<T, Failure>;

fn io_count(count: isize) -> io::Result<usize> {
    if count < 0 {
        Err(io::Error::from_raw_os_error(unsafe { bench_errno() }))
    } else {
        Ok(count as usize)
    }
}

struct Source;
impl Read for Source {
    fn read(&mut self, bytes: &mut [u8]) -> io::Result<usize> {
        io_count(unsafe { bench_source_read(bytes.as_mut_ptr(), bytes.len()) })
    }
}
impl Write for Source {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        io_count(unsafe { bench_request_write(bytes.as_ptr(), bytes.len()) })
    }
    fn flush(&mut self) -> io::Result<()> {
        let result = unsafe { bench_request_flush() };
        if result < 0 {
            Err(io::Error::from_raw_os_error(unsafe { bench_errno() }))
        } else {
            Ok(())
        }
    }
}

struct Uart;
impl Write for Uart {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        io_count(unsafe { bench_uart_write(bytes.as_ptr(), bytes.len()) })
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

fn retry(error: &io::Error) -> bool {
    matches!(
        error.kind(),
        io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted
    )
}

fn progress(result: io::Result<usize>, remaining: usize) -> Result<usize> {
    match result {
        Ok(count) if count != 0 && count <= remaining => Ok(count),
        Err(error) if retry(&error) => Ok(0),
        _ => Err(Failure::Io),
    }
}

struct Payload {
    bytes: Vec<u8>,
}
impl Payload {
    fn new(length: usize, fail: bool) -> Result<Self> {
        if fail {
            return Err(Failure::NoMemory);
        }
        let mut bytes = Vec::new();
        bytes
            .try_reserve_exact(length)
            .map_err(|_| Failure::NoMemory)?;
        bytes.resize(length, 0);
        unsafe {
            bench_payload_acquired(length);
        }
        Ok(Self { bytes })
    }
}
impl Drop for Payload {
    fn drop(&mut self) {
        unsafe { bench_payload_released(self.bytes.len()) };
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct Date {
    year: u16,
    month: u8,
    day: u8,
}

fn date(utc_ms: i64) -> Date {
    // Input UTC is checked against the scoped 2000..2100 domain first.
    let days = (utc_ms / 86_400_000) as i32 + 719_468;
    let era = days / 146_097;
    let doe = days % 146_097;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = mp + if mp < 10 { 3 } else { -9 };
    Date {
        year: (yoe + era * 400 + i32::from(month <= 2)) as u16,
        month: month as u8,
        day: day as u8,
    }
}

fn valid_date(value: Date) -> bool {
    let days = match value.month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if value.year % 4 == 0 && (value.year % 100 != 0 || value.year % 400 == 0) => 29,
        2 => 28,
        _ => return false,
    };
    (1..=days).contains(&value.day)
}

#[derive(Clone, Copy, Default)]
struct Time {
    utc_ms: i64,
    observed_us: u64,
    error_ns: u64,
}
impl Time {
    fn at(&self, now: u64) -> Result<(i64, u64)> {
        const FIRST: i64 = 946_684_800_000;
        const END: i64 = 4_102_444_800_000;
        if !(FIRST..END).contains(&self.utc_ms) {
            return Err(Failure::Invalid);
        }
        let age = now.checked_sub(self.observed_us).ok_or(Failure::Invalid)?;
        if age > 12_000_000 {
            return Err(Failure::Expired);
        }
        let utc = self
            .utc_ms
            .checked_add((age / 1_000) as i64)
            .ok_or(Failure::Invalid)?;
        if !(FIRST..END).contains(&utc) {
            return Err(Failure::Invalid);
        }
        let error = self
            .error_ns
            .checked_add(age)
            .and_then(|v| v.checked_add((age % 1_000) * 1_000))
            .ok_or(Failure::Invalid)?;
        Ok((utc, error))
    }

    fn day(&self, now: u64, transport: u64) -> Result<Date> {
        let latest = now.checked_add(transport).ok_or(Failure::Invalid)?;
        let (utc, error) = self.at(now)?;
        let (last, last_error) = self.at(latest)?;
        let first = utc
            .checked_sub(date_error(error)?)
            .ok_or(Failure::Invalid)?;
        let end = last
            .checked_add(date_error(last_error)?)
            .ok_or(Failure::Invalid)?;
        if first.div_euclid(86_400_000) != end.div_euclid(86_400_000) {
            return Err(Failure::Invalid);
        }
        Ok(date(utc))
    }

    fn initial(&self, now: u64, transport: u64, bytes: &mut [u8; 32]) -> Result<()> {
        let (utc, _) = self.at(now)?;
        let latest = now.checked_add(transport).ok_or(Failure::Invalid)?;
        let (_, error) = self.at(latest)?;
        let accuracy = transport
            .checked_mul(1_000)
            .and_then(|v| v.checked_add(error))
            .and_then(|v| v.checked_add(1_000_000))
            .ok_or(Failure::Invalid)?;
        if accuracy / 1_000_000_000 > u16::MAX as u64 {
            return Err(Failure::Invalid);
        }
        let day = date(utc);
        let seconds = (utc / 1_000 % 86_400) as u32;
        bytes.fill(0);
        bytes[..6].copy_from_slice(&[0xb5, 0x62, 0x13, 0x40, 24, 0]);
        let payload = &mut bytes[6..30];
        payload[0] = 0x10;
        payload[3] = 0x80;
        payload[4..6].copy_from_slice(&day.year.to_le_bytes());
        payload[6] = day.month;
        payload[7] = day.day;
        payload[8] = (seconds / 3_600) as u8;
        payload[9] = (seconds / 60 % 60) as u8;
        payload[10] = (seconds % 60) as u8;
        payload[12..16].copy_from_slice(&((utc % 1_000) as u32 * 1_000_000).to_le_bytes());
        payload[16..18].copy_from_slice(&((accuracy / 1_000_000_000) as u16).to_le_bytes());
        payload[20..24].copy_from_slice(&((accuracy % 1_000_000_000) as u32).to_le_bytes());
        let checksum = ubx_checksum(&bytes[2..30]);
        bytes[30..].copy_from_slice(&checksum);
        Ok(())
    }
}

fn date_error(ns: u64) -> Result<i64> {
    let ms = ns / 1_000_000 + u64::from(ns % 1_000_000 != 0) + 1;
    i64::try_from(ms).map_err(|_| Failure::Invalid)
}

fn ubx_checksum(bytes: &[u8]) -> [u8; 2] {
    let (mut a, mut b) = (0u8, 0u8);
    for &byte in bytes {
        a = a.wrapping_add(byte);
        b = b.wrapping_add(a);
    }
    [a, b]
}

enum Kind {
    Initial,
    Ephemeris(u8),
    Almanac(u8),
    Support(u8),
    Predicted(u8, Date),
}

fn record(data: &[u8], offset: usize, product: u32) -> Result<(usize, Kind)> {
    let rest = data.get(offset..).ok_or(Failure::Invalid)?;
    if rest.len() < 8 || rest[..2] != [0xb5, 0x62] {
        return Err(Failure::Invalid);
    }
    let length = u16::from_le_bytes([rest[4], rest[5]]) as usize;
    let frame = rest.get(..length + 8).ok_or(Failure::Invalid)?;
    if frame[length + 6..] != ubx_checksum(&frame[2..length + 6]) {
        return Err(Failure::Invalid);
    }
    if frame[2] != 0x13 {
        return Err(Failure::Unsupported);
    }
    let payload = &frame[6..length + 6];
    if payload.len() < 2 {
        return Err(Failure::Invalid);
    }
    if payload[1] != 0 {
        return Err(Failure::Unsupported);
    }
    let (expected, has_sv) = match (frame[3], payload[0], product) {
        (0x40, 0x10, _) => (24, false),
        (0, 1, 0) => (68, true),
        (0, 2, _) => (36, true),
        (0, 4, 0) => (40, false),
        (0, 5, 0) => (20, false),
        (0, 6, 0) => (16, false),
        (0x20, 0, 1) => (76, true),
        _ => return Err(Failure::Unsupported),
    };
    if payload.len() != expected || (has_sv && !(1..=32).contains(&payload[2])) {
        return Err(Failure::Invalid);
    }
    let kind = match (frame[3], payload[0]) {
        (0x40, _) => Kind::Initial,
        (0, 1) => Kind::Ephemeris(payload[2]),
        (0, 2) => Kind::Almanac(payload[2]),
        (0, value) => Kind::Support(value),
        _ => {
            if payload[3] != 0 {
                return Err(Failure::Unsupported);
            }
            let day = Date {
                year: 2000 + u16::from(payload[4]),
                month: payload[5],
                day: payload[6],
            };
            if !valid_date(day) {
                return Err(Failure::Invalid);
            }
            Kind::Predicted(payload[2], day)
        }
    };
    Ok((offset + frame.len(), kind))
}

fn unique(seen: &mut u32, sv: u8) -> Result<()> {
    let bit = 1u32 << (sv - 1);
    if *seen & bit != 0 {
        return Err(Failure::Invalid);
    }
    *seen |= bit;
    Ok(())
}

fn validate(data: &[u8], product: u32, selected: Option<Date>) -> Result<()> {
    let (mut orbital, mut almanac, mut support) = (0u32, 0u32, 0u8);
    let mut offset = 0;
    while offset < data.len() {
        let (end, kind) = record(data, offset, product)?;
        match kind {
            Kind::Initial => {}
            Kind::Ephemeris(sv) => unique(&mut orbital, sv)?,
            Kind::Almanac(sv) => unique(&mut almanac, sv)?,
            Kind::Support(value) => {
                let bit = 1u8 << value;
                if support & bit != 0 {
                    return Err(Failure::Invalid);
                }
                support |= bit;
            }
            Kind::Predicted(sv, day) if Some(day) == selected => unique(&mut orbital, sv)?,
            Kind::Predicted(..) => {}
        }
        offset = end;
    }
    if orbital == 0 {
        return Err(if product == 0 {
            Failure::Invalid
        } else {
            Failure::Expired
        });
    }
    Ok(())
}

fn next_record(data: &[u8], mut offset: usize, selected: Option<Date>) -> Option<(usize, usize)> {
    // Only called for the immutable allocation already checked by validate.
    while offset < data.len() {
        let end = offset + u16::from_le_bytes([data[offset + 4], data[offset + 5]]) as usize + 8;
        let id = data[offset + 3];
        if id != 0x40
            && (id != 0x20
                || Some(Date {
                    year: 2000 + u16::from(data[offset + 10]),
                    month: data[offset + 11],
                    day: data[offset + 12],
                }) == selected)
        {
            return Some((offset, end));
        }
        offset = end;
    }
    None
}

fn crc32(header: &[u8], data: &[u8]) -> u32 {
    let mut crc = !0u32;
    for &byte in header.iter().chain(data) {
        crc ^= u32::from(byte);
        for _ in 0..8 {
            crc = (crc >> 1) ^ (0xedb8_8320 & 0u32.wrapping_sub(crc & 1));
        }
    }
    !crc
}

// Qualification-only native file ABI. C translates headers and makes one
// native call; Rust retains the owner, exact-I/O loops and all error policy.
unsafe extern "C" {
    fn bench_file_open(path: *const c_char, create: i32) -> i32;
    fn bench_file_read(fd: i32, bytes: *mut u8, length: usize) -> isize;
    fn bench_file_write(fd: i32, bytes: *const u8, length: usize) -> isize;
    fn bench_file_sync(fd: i32) -> i32;
    fn bench_file_close(fd: i32) -> i32;
    fn bench_file_rename(from: *const c_char, to: *const c_char) -> i32;
    fn bench_file_unlink(path: *const c_char) -> i32;
    fn bench_file_error() -> i32;
}

struct NativeFile(i32);
impl NativeFile {
    fn open(path: &CStr, create: bool) -> Result<Self> {
        // SAFETY: the CStr remains live for this synchronous native operation.
        loop {
            let fd = unsafe { bench_file_open(path.as_ptr(), i32::from(create)) };
            if fd >= 0 {
                return Ok(Self(fd));
            }
            if unsafe { bench_file_error() } != 1 {
                return Err(Failure::Io);
            }
        }
    }

    fn read_exact(&mut self, mut bytes: &mut [u8]) -> Result<()> {
        while !bytes.is_empty() {
            // SAFETY: exclusive buffer borrow and owned live descriptor; the
            // native call cannot retain the pointer after it returns.
            let count = unsafe { bench_file_read(self.0, bytes.as_mut_ptr(), bytes.len()) };
            if count < 0 {
                if unsafe { bench_file_error() } == 1 {
                    continue;
                }
                return Err(Failure::Io);
            }
            if count == 0 {
                return Err(Failure::Invalid);
            }
            let count = count as usize;
            if count > bytes.len() {
                return Err(Failure::Io);
            }
            bytes = &mut bytes[count..];
        }
        Ok(())
    }

    fn write_all(&mut self, mut bytes: &[u8]) -> Result<()> {
        while !bytes.is_empty() {
            // SAFETY: the slice and owned descriptor remain live throughout
            // this synchronous native operation; no pointer is retained.
            let count = unsafe { bench_file_write(self.0, bytes.as_ptr(), bytes.len()) };
            if count < 0 {
                if unsafe { bench_file_error() } == 1 {
                    continue;
                }
                return Err(Failure::Io);
            }
            if count == 0 || count as usize > bytes.len() {
                return Err(Failure::Io);
            }
            bytes = &bytes[count as usize..];
        }
        Ok(())
    }

    fn sync_all(&self) -> Result<()> {
        // SAFETY: this non-Clone owner retains a live native descriptor.
        loop {
            if unsafe { bench_file_sync(self.0) } == 0 {
                return Ok(());
            }
            if unsafe { bench_file_error() } != 1 {
                return Err(Failure::Io);
            }
        }
    }
}
impl Drop for NativeFile {
    fn drop(&mut self) {
        // SAFETY: sole descriptor owner; close is attempted exactly once.
        // As in std File and the C control, cleanup ignores close errors.
        unsafe { bench_file_close(self.0) };
    }
}

fn remove_file(path: &CStr, missing_ok: bool) -> Result<()> {
    // SAFETY: borrowed CStr is valid for the synchronous native operation.
    let result = unsafe { bench_file_unlink(path.as_ptr()) };
    if result == 0 || (missing_ok && unsafe { bench_file_error() } == 2) {
        Ok(())
    } else {
        Err(Failure::Io)
    }
}

fn rename_file(from: &CStr, to: &CStr) -> Result<()> {
    // SAFETY: both borrowed CStrs remain live; native code retains neither.
    if unsafe { bench_file_rename(from.as_ptr(), to.as_ptr()) } == 0 {
        Ok(())
    } else {
        Err(Failure::Io)
    }
}

#[inline(never)]
fn load_cache(case: &BenchCase, path: &CStr) -> Result<Payload> {
    if case.product != 1 {
        return Err(Failure::Invalid);
    }
    let mut file = NativeFile::open(path, false)?;
    let mut header = [0u8; 18];
    file.read_exact(&mut header)?;
    if &header[..5] != b"NXAC\x01" || header[5..9] != case.format || header[9] != 1 {
        return Err(Failure::Invalid);
    }
    let length = u32::from_be_bytes(header[10..14].try_into().unwrap()) as usize;
    if length == 0 || length > case.max_bytes as usize {
        return Err(Failure::Invalid);
    }
    let mut payload = Payload::new(length, case.fail_allocation != 0)?;
    file.read_exact(&mut payload.bytes)?;
    match file.read_exact(&mut [0u8; 1]) {
        Err(Failure::Invalid) => {}
        Err(_) => return Err(Failure::Io),
        Ok(()) => return Err(Failure::Invalid),
    }
    if crc32(&header[..14], &payload.bytes)
        != u32::from_be_bytes(header[14..18].try_into().unwrap())
    {
        return Err(Failure::Invalid);
    }
    Ok(payload)
}

#[inline(never)]
fn save_cache(case: &BenchCase, payload: &Payload, path: &CStr, temporary: &CStr) -> Result<()> {
    if case.product != 1 {
        return Err(Failure::Invalid);
    }
    let mut header = [0u8; 18];
    header[..5].copy_from_slice(b"NXAC\x01");
    header[5..9].copy_from_slice(&case.format);
    header[9] = 1;
    header[10..14].copy_from_slice(&(payload.bytes.len() as u32).to_be_bytes());
    let checksum = crc32(&header[..14], &payload.bytes);
    header[14..].copy_from_slice(&checksum.to_be_bytes());
    remove_file(temporary, true)?;
    let mut file = NativeFile::open(temporary, true)?;
    let result = (|| {
        file.write_all(&header)?;
        file.write_all(&payload.bytes)?;
        if case.cache_fault == 1 {
            return Err(Failure::Io);
        }
        file.sync_all()?;
        drop(file);
        if case.cache_fault == 2 {
            return Err(Failure::Io);
        }
        rename_file(temporary, path)
    })();
    if result.is_err() {
        let _ = remove_file(temporary, false);
    }
    result
}

// Download scratch lives in the download call frame, as in the C control.
// The transaction retains only payload ownership, time and delivery state.
struct State {
    payload: Option<Payload>,
    time: Time,
    selected: Option<Date>,
    initial: [u8; 32],
    frame_start: usize,
    frame_end: usize,
    written: usize,
    transmitted: usize,
    transaction_deadline: u64,
    frame_deadline: u64,
    ready_at: u64,
    queued_until: u64,
}

impl State {
    fn new() -> Self {
        Self {
            payload: None,
            time: Time::default(),
            selected: None,
            initial: [0; 32],
            frame_start: 0,
            frame_end: 0,
            written: 0,
            transmitted: 0,
            transaction_deadline: 0,
            frame_deadline: 0,
            ready_at: 0,
            queued_until: 0,
        }
    }

    fn partial(&self) -> bool {
        let length = if self.frame_end == 0 {
            self.initial.len()
        } else {
            self.frame_end - self.frame_start
        };
        self.written != 0 && self.written < length
    }

    fn decode_header(&mut self, case: &BenchCase, header: &[u8; 26]) -> Result<()> {
        if &header[..4] != b"NXA1"
            || header[5..9] != case.format
            || u32::from(header[9]) != case.product
        {
            return Err(Failure::Invalid);
        }
        if header[4] != 0 {
            return Err(if header[10..].iter().all(|b| *b == 0) {
                Failure::Unavailable
            } else {
                Failure::Invalid
            });
        }
        let length = u32::from_be_bytes(header[22..26].try_into().unwrap()) as usize;
        if length == 0 || length > case.max_bytes as usize {
            return Err(Failure::Invalid);
        }
        self.time.utc_ms = i64::from_be_bytes(header[10..18].try_into().unwrap());
        self.time.error_ns =
            u64::from(u32::from_be_bytes(header[18..22].try_into().unwrap())) * 1_000_000;
        self.payload = Some(Payload::new(length, case.fail_allocation != 0)?);
        Ok(())
    }

    #[inline(never)]
    fn download(&mut self, case: &BenchCase, report: &mut BenchReport) -> Result<()> {
        let mut request = [0u8; 13];
        request[..4].copy_from_slice(b"NXA1");
        request[4..8].copy_from_slice(&case.format);
        request[8] = case.product as u8;
        request[9] = case.horizon as u8;
        request[10..].copy_from_slice(&case.max_bytes.to_be_bytes()[1..]);
        let mut header = [0u8; 26];
        let (mut written, mut header_read, mut body_read) = (0, 0, 0);
        let mut flushed = false;
        let mut deadline = 0;
        let mut source = Source;
        loop {
            let now = unsafe { bench_step() };
            if report.request_started_us == 0 {
                report.request_started_us = now;
                deadline = now.checked_add(45_000_000).ok_or(Failure::Invalid)?;
            }
            if now >= deadline {
                return Err(Failure::Timeout);
            }
            if written < request.len() {
                written += progress(source.write(&request[written..]), request.len() - written)?;
                continue;
            }
            if !flushed {
                match source.flush() {
                    Ok(()) => flushed = true,
                    Err(error) if retry(&error) => {}
                    Err(_) => return Err(Failure::Io),
                }
                continue;
            }
            if header_read < header.len() {
                let remaining = header.len() - header_read;
                header_read += progress(source.read(&mut header[header_read..]), remaining)?;
                if header_read == header.len() {
                    self.decode_header(case, &header)?;
                }
                continue;
            }
            let payload = self.payload.as_mut().ok_or(Failure::Invalid)?;
            let end = payload.bytes.len().min(body_read + 1024);
            body_read += progress(
                source.read(&mut payload.bytes[body_read..end]),
                end - body_read,
            )?;
            if body_read == payload.bytes.len() {
                report.received_us = now;
                self.time.observed_us = now;
                let elapsed = now
                    .checked_sub(report.request_started_us)
                    .and_then(|v| v.checked_add(1000))
                    .ok_or(Failure::Invalid)?;
                let delay = elapsed
                    .checked_add(elapsed.div_ceil(1000))
                    .ok_or(Failure::Invalid)?;
                self.time.error_ns = delay
                    .checked_mul(1000)
                    .and_then(|v| v.checked_add(self.time.error_ns))
                    .ok_or(Failure::Invalid)?;
                return Ok(());
            }
        }
    }

    fn inject(&mut self, case: &BenchCase, report: &mut BenchReport) -> Result<()> {
        let mut uart = Uart;
        loop {
            let now = unsafe { bench_step() };
            if case.cancel_after_tx != u32::MAX && self.transmitted >= case.cancel_after_tx as usize
            {
                return Err(Failure::Cancelled);
            }
            if now >= self.frame_deadline {
                return Err(Failure::Timeout);
            }
            if now < self.ready_at {
                continue;
            }
            let initial = self.frame_end == 0;
            let length = if initial {
                self.initial.len()
            } else {
                self.frame_end - self.frame_start
            };
            let mut transport = 0;
            if self.written == 0 {
                transport = (self.frame_deadline - now)
                    .checked_add(self.queued_until.saturating_sub(now))
                    .and_then(|v| v.checked_add(wire_us(length)))
                    .ok_or(Failure::Invalid)?;
                if let Some(selected) = self.selected {
                    if self.time.day(now, transport)? != selected {
                        return Err(Failure::Expired);
                    }
                }
                if initial {
                    self.time.initial(now, transport, &mut self.initial)?;
                }
            }
            let bytes = if initial {
                &self.initial[..]
            } else {
                &self.payload.as_ref().ok_or(Failure::Invalid)?.bytes
                    [self.frame_start..self.frame_end]
            };
            let count = progress(uart.write(&bytes[self.written..]), length - self.written)?;
            if count != 0 {
                if initial && self.written == 0 {
                    report.initial_at_us = now;
                    report.initial_transport_us = transport;
                }
                self.written += count;
                self.transmitted += count;
                self.queued_until = self
                    .queued_until
                    .max(now)
                    .checked_add(wire_us(count))
                    .ok_or(Failure::Invalid)?;
            }
            if self.written == length {
                let data = &self.payload.as_ref().ok_or(Failure::Invalid)?.bytes;
                let Some((start, end)) = next_record(data, self.frame_end, self.selected) else {
                    return Ok(());
                };
                self.frame_start = start;
                self.frame_end = end;
                self.written = 0;
                self.ready_at = self
                    .queued_until
                    .checked_add(20_000)
                    .ok_or(Failure::Invalid)?;
                self.frame_deadline = self
                    .ready_at
                    .checked_add(1_000_000)
                    .ok_or(Failure::Invalid)?
                    .min(self.transaction_deadline);
            }
        }
    }

    fn run(&mut self, case: &BenchCase, report: &mut BenchReport) -> Result<()> {
        if case.product > 1
            || case.horizon > 255
            || case.max_bytes == 0
            || case.max_bytes > 65_536
            || case.acquisition > 2
            || case.cache_fault > 2
            || (case.product == 0 && case.horizon != 0)
            || (case.product == 1 && case.horizon == 0)
            || (case.acquisition != 0
                && (case.cache_path.is_null() || case.temporary_path.is_null()))
        {
            return Err(Failure::Invalid);
        }
        if case.acquisition == 2 {
            unsafe { bench_step() };
            report.received_us = case.fresh_observed_us;
            let loaded = load_cache(case, unsafe { case_path(case.cache_path)? });
            self.time = Time {
                utc_ms: case.fresh_utc_ms,
                observed_us: case.fresh_observed_us,
                error_ns: u64::from(case.fresh_error_ms) * 1_000_000,
            };
            unsafe { bench_observe() };
            self.payload = Some(loaded?);
        } else {
            self.download(case, report)?;
            if case.acquisition == 1 {
                let payload = self.payload.as_ref().ok_or(Failure::Invalid)?;
                let saved = unsafe { case_path(case.cache_path) }.and_then(|path| {
                    unsafe { case_path(case.temporary_path) }
                        .and_then(|temporary| save_cache(case, payload, path, temporary))
                });
                report.cache_saved = u32::from(saved.is_ok());
                unsafe { bench_observe() };
            }
        }
        let mut busy = case.busy_polls;
        loop {
            let now = unsafe { bench_step() };
            if busy != 0 {
                busy -= 1;
                continue;
            }
            if &case.format != b"MGA1" {
                return Err(Failure::Unsupported);
            }
            self.selected = if case.product == 1 {
                Some(self.time.day(now, 0)?)
            } else {
                None
            };
            let payload = self.payload.as_ref().ok_or(Failure::Invalid)?;
            validate(&payload.bytes, case.product, self.selected)?;
            self.time.initial(now, 0, &mut self.initial)?;
            self.transaction_deadline = now.checked_add(30_000_000).ok_or(Failure::Invalid)?;
            self.frame_deadline = now.checked_add(1_000_000).ok_or(Failure::Invalid)?;
            break;
        }
        self.inject(case, report)
    }
}

fn wire_us(bytes: usize) -> u64 {
    (bytes as u64 * 10_000_000).div_ceil(115_200)
}

// The benchmark caller owns NUL-terminated paths for the entire aiding_run call.
unsafe fn case_path<'a>(pointer: *const c_char) -> Result<&'a CStr> {
    if pointer.is_null() {
        return Err(Failure::Invalid);
    }
    Ok(unsafe { CStr::from_ptr(pointer) })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn aiding_run(case: *const BenchCase, report: *mut BenchReport) -> i32 {
    if case.is_null() || report.is_null() {
        return -1;
    }
    let case = unsafe { &*case };
    let report = unsafe { &mut *report };
    *report = BenchReport {
        result: 0,
        quarantined: 0,
        cache_saved: 0,
        state_bytes: std::mem::size_of::<State>() as u32,
        request_started_us: 0,
        received_us: 0,
        initial_at_us: 0,
        initial_transport_us: 0,
    };
    {
        let mut state = State::new();
        if let Err(error) = state.run(case, report) {
            report.result = error as u32;
            report.quarantined = u32::from(
                matches!(error, Failure::Io | Failure::Cancelled | Failure::Timeout)
                    && state.partial(),
            );
        }
    }
    unsafe { bench_observe() };
    0
}
