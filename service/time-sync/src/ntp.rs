//! One caller-driven, unauthenticated NTPv4 exchange. This source never reads
//! or writes the wall clock. The caller admits the server, supplies an era
//! pivot and fresh nonce, and owns retries, waiting and suspend cancellation.

use std::{
    io,
    net::{SocketAddr, UdpSocket},
    time::{Duration, Instant, SystemTime},
};

use crate::{Epoch, Observation};

const HEADER: usize = 48;
const UNIX_EPOCH_NTP: u32 = 2_208_988_800;
const HALF_ERA: u32 = 1 << 31;

#[derive(Clone, Copy, Debug)]
pub struct Config {
    /// Nonzero exchange expiry; unrelated packets never extend it. Deadline
    /// checks cannot interrupt a kernel operation on an unqualified target.
    pub timeout: Duration,
    /// Approximate UTC known to be less than half an NTP era (about 68 years)
    /// from the server. A build date can suffice; unknown realtime cannot.
    pub era_pivot: SystemTime,
    /// Monotonic oscillator error relative to actual elapsed time, below 1e6.
    pub drift_ppm: u32,
    /// Nonzero bound on each monotonic read's quantization. The controller's
    /// paired-read bound can be reused when it also bounds these reads.
    pub clock_resolution: Duration,
}

#[derive(Debug)]
pub enum Error {
    InvalidConfig,
    Io(io::Error),
    Timeout,
    Completed,
    /// Increase the previous interval as well as respecting this server hint,
    /// clamped to 64..=8192 seconds. This query does not schedule another request.
    RateLimited {
        minimum_interval: Duration,
    },
    /// DENY or RSTR: stop querying this server.
    Denied,
    Unsynchronized,
    /// Leap announcements need the caller's common POSIX/leap convention.
    UnsupportedLeap,
}

/// Owns one connected nonblocking socket and at most one observation. Polling
/// does not wait for a datagram when the target provides std's nonblocking
/// socket behavior, and never sends again. Dropping the query closes its socket.
/// Discard it on suspend or connectivity teardown rather than relabeling its epoch.
#[derive(Debug)]
pub struct Query {
    socket: UdpSocket,
    peer: SocketAddr,
    source: usize,
    epoch: Epoch,
    nonce: [u8; 8],
    config: Config,
    sent: Instant,
    deadline: Option<Instant>,
}

impl Query {
    /// Send once to the caller-selected peer. Bind an ephemeral local port and
    /// supply a fresh unpredictable nonzero nonce for each exchange. Matching
    /// the nonce and peer does not authenticate the server or its error claims.
    /// Only plain 48-byte replies are supported, without extensions or a MAC.
    pub fn start(
        socket: UdpSocket,
        peer: SocketAddr,
        source: usize,
        epoch: Epoch,
        nonce: [u8; 8],
        config: Config,
    ) -> Result<Self, Error> {
        if nonce == [0; 8]
            || config.timeout.is_zero()
            || config.clock_resolution.is_zero()
            || config.drift_ppm >= 1_000_000
            || unix_parts(config.era_pivot).is_none()
            || elapsed_bound(config.timeout, config).is_none()
        {
            return Err(Error::InvalidConfig);
        }
        let deadline = Instant::now()
            .checked_add(config.timeout)
            .ok_or(Error::InvalidConfig)?;
        socket.set_nonblocking(true).map_err(Error::Io)?;
        socket.connect(peer).map_err(Error::Io)?;
        let mut request = [0; HEADER];
        request[0] = 0x23; // Version 4, client; SNTP request poll may remain zero.
        request[40..].copy_from_slice(&nonce);
        let sent = Instant::now();
        if sent >= deadline {
            return Err(Error::Timeout);
        }
        if socket.send(&request).map_err(Error::Io)? != HEADER {
            return Err(Error::Io(io::ErrorKind::WriteZero.into()));
        }
        if Instant::now() >= deadline {
            return Err(Error::Timeout);
        }
        Ok(Self {
            socket,
            peer,
            source,
            epoch,
            nonce,
            config,
            sent,
            deadline: Some(deadline),
        })
    }

    /// Consume at most one datagram. `None` means pending, including discarded
    /// malformed/unrelated packets. Any error or observation ends the query;
    /// subsequent polls return `Completed`. The caller owns poll scheduling.
    pub fn poll(&mut self) -> Result<Option<Observation>, Error> {
        let deadline = self.deadline.ok_or(Error::Completed)?;
        if Instant::now() >= deadline {
            self.deadline = None;
            return Err(Error::Timeout);
        }
        // One extra byte distinguishes a plain header from a truncated longer
        // datagram, without a large receive buffer or extension parser.
        let mut packet = [0; HEADER + 1];
        let received = self.socket.recv_from(&mut packet);
        let at = Instant::now();
        if at >= deadline {
            self.deadline = None;
            return Err(Error::Timeout);
        }
        let result = match received {
            Ok((size, peer)) if peer == self.peer => {
                let elapsed = at
                    .checked_duration_since(self.sent)
                    .and_then(|elapsed| elapsed_bound(elapsed, self.config));
                match elapsed {
                    Some(elapsed) => {
                        response(&packet[..size], self.nonce, self.config.era_pivot, elapsed).map(
                            |sample| {
                                sample.map(|(utc, uncertainty)| Observation {
                                    source: self.source,
                                    epoch: self.epoch,
                                    at,
                                    utc,
                                    uncertainty,
                                })
                            },
                        )
                    }
                    None => Ok(None),
                }
            }
            Ok(_) => Ok(None),
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => Ok(None),
            Err(error) => Err(Error::Io(error)),
        };
        if !matches!(result, Ok(None)) {
            self.deadline = None;
        }
        result
    }

    /// The fixed timeout, or `None` after an observation or terminal error.
    pub fn deadline(&self) -> Option<Instant> {
        self.deadline
    }
}

fn elapsed_bound(elapsed: Duration, config: Config) -> Option<Duration> {
    let rounded = elapsed.checked_add(config.clock_resolution.checked_mul(2)?)?;
    crate::scale(rounded, 1_000_000, 1_000_000 - config.drift_ppm, true).ok()
}

fn response(
    packet: &[u8],
    nonce: [u8; 8],
    pivot: SystemTime,
    elapsed: Duration,
) -> Result<Option<(SystemTime, Duration)>, Error> {
    if packet.len() != HEADER || packet[0] & 0x3f != 0x24 || packet[24..32] != nonce {
        return Ok(None);
    }
    // KoD timestamps and leap state are not ordinary time measurements.
    if packet[1] == 0 {
        return match &packet[12..16] {
            b"RATE" => Err(Error::RateLimited {
                minimum_interval: Duration::from_secs(1 << (packet[2] as i8).clamp(6, 13)),
            }),
            b"DENY" | b"RSTR" => Err(Error::Denied),
            _ => Ok(None),
        };
    }
    if packet[1] >= 16 || packet[0] >> 6 == 3 {
        return Err(Error::Unsynchronized);
    }
    if packet[0] >> 6 != 0 {
        return Err(Error::UnsupportedLeap);
    }
    Ok(sample(packet, pivot, elapsed))
}

fn sample(packet: &[u8], pivot: SystemTime, elapsed: Duration) -> Option<(SystemTime, Duration)> {
    let received = timestamp(&packet[32..40], pivot)?;
    let sent = timestamp(&packet[40..48], pivot)?;
    if sent.duration_since(received).ok()? > elapsed {
        return None;
    }
    let half = crate::scale(elapsed, 1, 2, false).ok()?;
    // The entire elapsed interval bounds possible return-path delay. Keeping
    // server processing in it needs an error bound only on the transmit stamp,
    // even if the server corrected its clock after recording its receive stamp.
    let utc = sent.checked_add(half)?;
    let uncertainty = quality(packet)?
        .checked_add(half)?
        .checked_add(Duration::from_nanos(u64::from(elapsed.subsec_nanos() % 2)))?;
    Some((utc, uncertainty))
}

fn quality(packet: &[u8]) -> Option<Duration> {
    let delay = i32::from_be_bytes(packet[4..8].try_into().ok()?).max(0) as u64;
    let dispersion = u64::from(u32::from_be_bytes(packet[8..12].try_into().ok()?));
    let exponent = packet[3] as i8;
    let precision = if exponent >= 0 {
        Duration::from_secs(1u64.checked_shl(exponent as u32)?)
    } else {
        let bits = u32::from(exponent.unsigned_abs());
        Duration::from_nanos(if bits >= 30 {
            1
        } else {
            1_000_000_000u64.div_ceil(1 << bits)
        })
    };
    Duration::from_nanos((delay * 1_000_000_000).div_ceil(131_072))
        .checked_add(Duration::from_nanos(
            (dispersion * 1_000_000_000).div_ceil(65_536),
        ))?
        .checked_add(precision)?
        .checked_add(Duration::from_nanos(1)) // NTP fraction conversion rounds down.
}

fn timestamp(bytes: &[u8], pivot: SystemTime) -> Option<SystemTime> {
    let seconds = u32::from_be_bytes(bytes[..4].try_into().ok()?);
    let fraction = u32::from_be_bytes(bytes[4..].try_into().ok()?);
    if seconds == 0 && fraction == 0 {
        return None;
    }
    let (pivot_seconds, pivot_nanos) = unix_parts(pivot)?;
    // Work in Unix whole seconds modulo one era, avoiding an epoch addition
    // that would narrow the i64 range. Fractions decide the half-era boundary.
    let distance = seconds
        .wrapping_sub(UNIX_EPOCH_NTP)
        .wrapping_sub(pivot_seconds as u32);
    let fraction_scaled = u64::from(fraction) * 1_000_000_000;
    let delta = if distance == HALF_ERA {
        match fraction_scaled.cmp(&(u64::from(pivot_nanos) << 32)) {
            std::cmp::Ordering::Less => i64::from(HALF_ERA),
            std::cmp::Ordering::Greater => -i64::from(HALF_ERA),
            std::cmp::Ordering::Equal => return None,
        }
    } else {
        i64::from(distance as i32)
    };
    let seconds = pivot_seconds.checked_add(delta)?;
    let nanos = (fraction_scaled >> 32) as u32;
    if seconds >= 0 {
        SystemTime::UNIX_EPOCH.checked_add(Duration::new(seconds as u64, nanos))
    } else if nanos == 0 {
        SystemTime::UNIX_EPOCH.checked_sub(Duration::from_secs(seconds.unsigned_abs()))
    } else {
        SystemTime::UNIX_EPOCH.checked_sub(Duration::new(
            seconds.unsigned_abs() - 1,
            1_000_000_000 - nanos,
        ))
    }
}

fn unix_parts(time: SystemTime) -> Option<(i64, u32)> {
    match time.duration_since(SystemTime::UNIX_EPOCH) {
        Ok(value) => Some((i64::try_from(value.as_secs()).ok()?, value.subsec_nanos())),
        Err(error) => {
            let value = error.duration();
            let seconds = if value.as_secs() == 0 {
                0
            } else {
                -i64::try_from(value.as_secs() - 1).ok()? - 1
            };
            if value.subsec_nanos() == 0 {
                Some((seconds, 0))
            } else {
                Some((
                    seconds.checked_sub(1)?,
                    1_000_000_000 - value.subsec_nanos(),
                ))
            }
        }
    }
}

#[cfg(test)]
mod tests;
