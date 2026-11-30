//! M9 GPS assistance profile. Orbital bytes stay opaque and owned by this driver.
use crate::{aiding, ubx, DriverError, AIDING_FORMAT, MAX_AIDING_BYTES};
use peripheral::gnss::aiding::{Aid, Artifact, Outcome, Product, Progress, SubmitError, TimeAid};
use std::{
    io::Write,
    ops::Range,
    time::{Duration, Instant},
};

// The u-blox host guide's "Flow control" section warns against overrunning
// receiver input: https://support.thingstream.io/hc/en-gb/articles/19691577215004
// Twenty milliseconds after estimated 8N1 drain is our conservative policy,
// not a vendor-guaranteed acceptance interval. Hardware qualification remains
// necessary. The owner sleeps until this wake and keeps reading NAV/TIM traffic.
const FRAME_PAUSE: Duration = Duration::from_millis(20);
const FRAME_WRITE_BUDGET: Duration = Duration::from_secs(1);

pub(super) struct Transfer {
    data: Box<[u8]>,
    time: TimeAid,
    initial: ubx::Command,
    // Empty only for the locally generated initial time frame.
    frame: Range<usize>,
    written: usize,
    deadline: Instant,
    frame_deadline: Instant,
    wait_until: Option<Instant>,
    // MGA-ANO's date bytes: year since 2000, month, day. None means live.
    date: Option<[u8; 3]>,
}

impl Transfer {
    pub(super) fn new(
        artifact: Artifact,
        time: TimeAid,
        now_us: u64,
        deadline: Instant,
    ) -> Result<Self, SubmitError> {
        if artifact.format != AIDING_FORMAT {
            return Err(SubmitError::Unsupported);
        }
        if artifact.data.is_empty() || artifact.data.len() > MAX_AIDING_BYTES {
            return Err(SubmitError::InvalidInput);
        }
        let now = Instant::now();
        if deadline <= now {
            return Err(SubmitError::Expired);
        }
        let date = match artifact.product {
            Product::Live => None,
            Product::Predicted => Some(current_day(time, now_us, Duration::ZERO)?),
        };
        // Scan the complete, bounded immutable allocation before any write.
        // A valid prefix must never hide a truncated or unsupported suffix.
        validate(&artifact.data, artifact.product, date)?;
        let initial = aiding::encode(Aid::Time(time), now_us, Duration::ZERO)?;
        Ok(Self {
            data: artifact.data,
            time,
            initial,
            frame: 0..0,
            written: 0,
            deadline,
            frame_deadline: (now + FRAME_WRITE_BUDGET).min(deadline),
            wait_until: None,
            date,
        })
    }

    pub(super) fn deadline(&self) -> Instant {
        self.frame_deadline
    }

    pub(super) fn partial(&self) -> bool {
        self.written != 0 && self.written < self.bytes().len()
    }

    fn bytes(&self) -> &[u8] {
        if self.frame.is_empty() {
            &self.initial
        } else {
            &self.data[self.frame.clone()]
        }
    }

    pub(super) fn advance(
        &mut self,
        io: &mut impl Write,
        queued_until: &mut Option<Instant>,
        baud: u32,
        now: Instant,
        now_us: u64,
    ) -> Result<Progress, DriverError> {
        if let Some(until) = self.wait_until {
            if now < until {
                return Ok(Progress::WaitingUntil(until));
            }
            self.wait_until = None;
        }
        if self.written == 0 {
            let backlog =
                queued_until.map_or(Duration::ZERO, |until| until.saturating_duration_since(now));
            let transport = self
                .frame_deadline
                .duration_since(now)
                .saturating_add(backlog)
                .saturating_add(aiding::wire_time(self.bytes().len(), baud));
            if let Some(selected) = self.date {
                match current_day(self.time, now_us, transport) {
                    Ok(date) if date == selected => {}
                    Ok(_) => return Ok(Progress::Complete(Err(SubmitError::Expired))),
                    Err(error) => return Ok(Progress::Complete(Err(error))),
                }
            }
            if self.frame.is_empty() {
                // Captured INI-TIME_UTC is never replayed. Rebuild the current
                // estimate until its first byte is accepted, then keep it fixed.
                self.initial = match aiding::encode(Aid::Time(self.time), now_us, transport) {
                    Ok(initial) => initial,
                    Err(error) => return Ok(Progress::Complete(Err(error))),
                };
            }
        }
        let bytes = if self.frame.is_empty() {
            &*self.initial
        } else {
            &self.data[self.frame.clone()]
        };
        if !aiding::write_frame(io, bytes, &mut self.written, queued_until, baud, now)? {
            return Ok(Progress::WritingUntil(self.frame_deadline));
        }
        let Some(next) = next_selected(&self.data, self.frame.end, self.date) else {
            // MGA ACK prefixes cannot distinguish delayed replies for the same
            // record/SV from this transaction. A complete write is unconfirmed.
            return Ok(Progress::Complete(Ok(Outcome::Unconfirmed)));
        };
        self.frame = next;
        self.written = 0;
        let until = queued_until
            .unwrap_or(now)
            .checked_add(FRAME_PAUSE)
            .ok_or(DriverError::Io)?;
        self.wait_until = Some(until);
        self.frame_deadline = until
            .checked_add(FRAME_WRITE_BUDGET)
            .ok_or(DriverError::Io)?
            .min(self.deadline);
        Ok(Progress::WaitingUntil(until))
    }
}

enum Kind {
    InitialTime,
    Ephemeris(u8),
    Almanac(u8),
    Support(u8),
    Predicted { sv: u8, date: [u8; 3] },
}

fn validate(data: &[u8], product: Product, date: Option<[u8; 3]>) -> Result<(), SubmitError> {
    let (mut orbital, mut almanac, mut support) = (0u32, 0u32, 0u8);
    let mut offset = 0;
    while offset < data.len() {
        let frame = checked_frame(data, offset)?;
        match kind(frame, product)? {
            Kind::InitialTime => {}
            Kind::Ephemeris(sv) => unique_sv(&mut orbital, sv)?,
            Kind::Almanac(sv) => unique_sv(&mut almanac, sv)?,
            Kind::Support(kind) => {
                let bit = 1 << kind;
                if support & bit != 0 {
                    return Err(SubmitError::InvalidInput);
                }
                support |= bit;
            }
            Kind::Predicted { sv, date: record } if Some(record) == date => {
                unique_sv(&mut orbital, sv)?;
            }
            Kind::Predicted { .. } => {}
        }
        offset += frame.len();
    }
    if orbital == 0 {
        return Err(match product {
            Product::Live => SubmitError::InvalidInput,
            Product::Predicted => SubmitError::Expired,
        });
    }
    Ok(())
}

fn unique_sv(seen: &mut u32, sv: u8) -> Result<(), SubmitError> {
    let bit = 1 << (sv - 1);
    if *seen & bit != 0 {
        return Err(SubmitError::InvalidInput);
    }
    *seen |= bit;
    Ok(())
}

fn checked_frame(data: &[u8], offset: usize) -> Result<&[u8], SubmitError> {
    let rest = &data[offset..];
    if rest.len() < 8 || rest[..2] != [0xb5, 0x62] {
        return Err(SubmitError::InvalidInput);
    }
    let length = usize::from(u16::from_le_bytes([rest[4], rest[5]]));
    let frame = rest.get(..length + 8).ok_or(SubmitError::InvalidInput)?;
    let (a, b) = kinavis_ubx::checksum(frame[2], frame[3], &frame[6..length + 6]);
    if frame[length + 6..] != [a, b] {
        return Err(SubmitError::InvalidInput);
    }
    Ok(frame)
}

// UBX-21022436 R02, 3.13.2 (ANO), 3.13.8 (GPS), 3.13.9.3 (INI-TIME_UTC):
// https://content.u-blox.com/sites/default/files/u-blox-M9-SPG-4.04_InterfaceDescription_UBX-21022436.pdf
fn kind(frame: &[u8], product: Product) -> Result<Kind, SubmitError> {
    if frame[2] != 0x13 {
        return Err(SubmitError::Unsupported);
    }
    let payload = &frame[6..frame.len() - 2];
    if payload.len() < 2 {
        return Err(SubmitError::InvalidInput);
    }
    if payload[1] != 0 {
        return Err(SubmitError::Unsupported);
    }
    let (length, sv) = match (frame[3], payload[0], product) {
        (0x40, 0x10, _) => (24, false),
        (0, 1, Product::Live) => (68, true),
        (0, 2, _) => (36, true),
        (0, 4, Product::Live) => (40, false),
        (0, 5, Product::Live) => (20, false),
        (0, 6, Product::Live) => (16, false),
        (0x20, 0, Product::Predicted) => (76, true),
        _ => return Err(SubmitError::Unsupported),
    };
    if payload.len() != length || (sv && !(1..=32).contains(&payload[2])) {
        return Err(SubmitError::InvalidInput);
    }
    Ok(match (frame[3], payload[0]) {
        (0x40, _) => Kind::InitialTime,
        (0, 1) => Kind::Ephemeris(payload[2]),
        (0, 2) => Kind::Almanac(payload[2]),
        (0, kind) => Kind::Support(kind),
        _ => {
            if payload[3] != 0 {
                return Err(SubmitError::Unsupported); // Only GPS in this profile.
            }
            let date = [payload[4], payload[5], payload[6]];
            if !valid_date(2000 + u16::from(date[0]), date[1], date[2]) {
                return Err(SubmitError::InvalidInput);
            }
            Kind::Predicted {
                sv: payload[2],
                date,
            }
        }
    })
}

// The allocation was completely validated before ownership entered Transfer.
// Walk it without allocating a frame index or copying orbital payloads.
fn next_selected(data: &[u8], mut offset: usize, date: Option<[u8; 3]>) -> Option<Range<usize>> {
    while offset < data.len() {
        let end =
            offset + usize::from(u16::from_le_bytes([data[offset + 4], data[offset + 5]])) + 8;
        let id = data[offset + 3];
        let selected = id != 0x40
            && (id != 0x20
                || Some([data[offset + 10], data[offset + 11], data[offset + 12]]) == date);
        if selected {
            return Some(offset..end);
        }
        offset = end;
    }
    None
}

fn current_day(time: TimeAid, now_us: u64, transport: Duration) -> Result<[u8; 3], SubmitError> {
    let latest_us = aiding::ceil_micros(transport)
        .and_then(|delay| now_us.checked_add(delay))
        .ok_or(SubmitError::InvalidInput)?;
    let (utc_ms, error) = time.at(now_us)?;
    let (latest_ms, latest_error) = time.at(latest_us)?;
    const DAY_MS: i64 = 86_400_000;
    // Round uncertainty outward to the UTC input's millisecond representation,
    // and require the whole interval through receipt to identify one UTC day.
    let first = utc_ms
        .checked_sub(date_error_ms(error)?)
        .ok_or(SubmitError::InvalidInput)?
        .div_euclid(DAY_MS);
    let last = latest_ms
        .checked_add(date_error_ms(latest_error)?)
        .ok_or(SubmitError::InvalidInput)?
        .div_euclid(DAY_MS);
    if first != last {
        return Err(SubmitError::InvalidInput);
    }
    let utc_ms = u64::try_from(utc_ms).map_err(|_| SubmitError::InvalidInput)?;
    let (year, month, day) =
        ubx::utc_date(utc_ms / DAY_MS as u64).map_err(|_| SubmitError::InvalidInput)?;
    let year = year
        .checked_sub(2000)
        .and_then(|year| u8::try_from(year).ok())
        .ok_or(SubmitError::InvalidInput)?;
    Ok([year, month, day])
}

fn date_error_ms(error: Duration) -> Result<i64, SubmitError> {
    error
        .as_secs()
        .checked_mul(1_000)
        .and_then(|ms| ms.checked_add(u64::from(error.subsec_nanos().div_ceil(1_000_000))))
        .and_then(|ms| ms.checked_add(1)) // Millisecond encoding allowance.
        .and_then(|ms| i64::try_from(ms).ok())
        .ok_or(SubmitError::InvalidInput)
}

fn valid_date(year: u16, month: u8, day: u8) -> bool {
    let days = match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if year % 4 == 0 && (year % 100 != 0 || year % 400 == 0) => 29,
        2 => 28,
        _ => return false,
    };
    (1..=days).contains(&day)
}
