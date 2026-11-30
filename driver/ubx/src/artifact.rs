//! M9 assistance profile: validate and select opaque orbital records.
use crate::{aiding, ubx};
use peripheral::gnss::aiding::{Product, SubmitError, TimeAid};
use std::{ops::Range, time::Duration};

enum Kind {
    InitialTime,
    Ephemeris(Satellite),
    Almanac(Satellite),
    Support(u8),
    Predicted { sv: Satellite, date: [u8; 3] },
}

struct Satellite {
    constellation: usize,
    id: u8,
}

impl Satellite {
    fn mark(self, seen: &mut [u64; 5]) -> Result<(), SubmitError> {
        let mask = &mut seen[self.constellation];
        let bit = 1 << (self.id - 1);
        if *mask & bit != 0 {
            return Err(SubmitError::InvalidInput);
        }
        *mask |= bit;
        Ok(())
    }
}

pub(super) fn validate(
    data: &[u8],
    product: Product,
    date: Option<[u8; 3]>,
) -> Result<(), SubmitError> {
    let (mut orbital, mut almanac, mut support) = ([0; 5], [0; 5], 0u8);
    let mut offset = 0;
    while offset < data.len() {
        let frame = checked_frame(data, offset)?;
        match kind(frame, product)? {
            Kind::InitialTime => {}
            Kind::Ephemeris(sv) => sv.mark(&mut orbital)?,
            Kind::Almanac(sv) => sv.mark(&mut almanac)?,
            Kind::Support(kind) => {
                let bit = 1 << kind;
                if support & bit != 0 {
                    return Err(SubmitError::InvalidInput);
                }
                support |= bit;
            }
            Kind::Predicted { sv, date: record } if Some(record) == date => {
                sv.mark(&mut orbital)?;
            }
            Kind::Predicted { .. } => {}
        }
        offset += frame.len();
    }
    if orbital == [0; 5] {
        return Err(match product {
            Product::Live => SubmitError::InvalidInput,
            Product::Predicted => SubmitError::Expired,
        });
    }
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

// Layouts and satellite identifiers from UBX-21022436 R02, sections 1.5.3 and 3.13.
fn kind(frame: &[u8], product: Product) -> Result<Kind, SubmitError> {
    let payload = &frame[6..frame.len() - 2];
    if payload.len() < 2 {
        return Err(SubmitError::InvalidInput);
    }
    if frame[2] != 0x13 || payload[1] != 0 {
        return Err(SubmitError::Unsupported);
    }
    let id = frame[3];
    let subtype = payload[0];
    let length = match (id, subtype, product) {
        (0x40, 0x10, _) => return sized(payload, 24, Kind::InitialTime),
        (0, 4, Product::Live) => return sized(payload, 40, Kind::Support(4)),
        (0, 5, Product::Live) => return sized(payload, 20, Kind::Support(5)),
        (0, 6, Product::Live) => return sized(payload, 16, Kind::Support(6)),
        (0x20, 0, Product::Predicted) => 76,
        (0, 2, Product::Predicted) => 36,
        (_, 1 | 2, Product::Live) => {
            let (ephemeris, almanac) = match id {
                0 => (68, 36), // GPS
                2 => (76, 32), // Galileo
                3 => (88, 40), // BeiDou D1/D2
                5 => (68, 36), // QZSS
                6 => (48, 36), // GLONASS
                _ => return Err(SubmitError::Unsupported),
            };
            if subtype == 1 {
                ephemeris
            } else {
                almanac
            }
        }
        _ => return Err(SubmitError::Unsupported),
    };
    if payload.len() != length {
        return Err(SubmitError::InvalidInput);
    }
    let (constellation, max_sv) = match id {
        0 | 0x20 => (0, 32),
        2 => (1, 36),
        3 if subtype == 1 => (2, 37), // M9 uses the D1/D2 layout through B37.
        3 => (2, 63),
        5 => (3, 10),
        6 => (4, 32),
        _ => return Err(SubmitError::Unsupported),
    };
    let sv = Satellite {
        constellation,
        id: payload[2],
    };
    if !(1..=max_sv).contains(&sv.id) {
        return Err(SubmitError::InvalidInput);
    }
    match subtype {
        1 => Ok(Kind::Ephemeris(sv)),
        2 => Ok(Kind::Almanac(sv)),
        _ => {
            if payload[3] != 0 {
                return Err(SubmitError::Unsupported); // Daily MGA-ANO remains GPS.
            }
            let date = [payload[4], payload[5], payload[6]];
            if !valid_date(2000 + u16::from(date[0]), date[1], date[2]) {
                return Err(SubmitError::InvalidInput);
            }
            Ok(Kind::Predicted { sv, date })
        }
    }
}

fn sized(payload: &[u8], length: usize, kind: Kind) -> Result<Kind, SubmitError> {
    if payload.len() == length {
        Ok(kind)
    } else {
        Err(SubmitError::InvalidInput)
    }
}

// The allocation was completely validated before ownership entered Transfer.
// Walk it without allocating a frame index or copying orbital payloads.
pub(super) fn next_selected(
    data: &[u8],
    mut offset: usize,
    date: Option<[u8; 3]>,
) -> Option<Range<usize>> {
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

pub(super) fn current_day(
    time: TimeAid,
    now_us: u64,
    transport: Duration,
) -> Result<[u8; 3], SubmitError> {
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
