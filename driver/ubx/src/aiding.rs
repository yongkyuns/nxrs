//! Bounded seed/artifact writes, advanced by the existing UART owner.
use crate::{artifact, ubx, DriverError, AIDING_FORMAT, MAX_AIDING_BYTES};
use peripheral::gnss::aiding::{Aid, Artifact, Outcome, Product, Progress, SubmitError, TimeAid};
use std::{
    io::{ErrorKind, Write},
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

#[derive(Default)]
pub(super) struct Aiding {
    pending: Option<Transfer>,
    // Account for earlier accepted writes still serializing at the configured
    // baud. The transport must be the sole owner of an unthrottled 8N1 UART.
    queued_until: Option<Instant>,
    incomplete: bool,
}

struct Transfer {
    source: Source,
    initial: ubx::Command,
    written: usize,
    deadline: Instant,
    frame_deadline: Instant,
    wait_until: Option<Instant>,
}

enum Source {
    Seed(Aid),
    Artifact(Orbits),
}

struct Orbits {
    time: TimeAid,
    data: Box<[u8]>,
    // Empty until the locally generated time frame is completely written.
    frame: Range<usize>,
    // MGA-ANO date, or None for live.
    date: Option<[u8; 3]>,
}

impl Source {
    fn aid(&self) -> Aid {
        match self {
            Self::Seed(aid) => *aid,
            Self::Artifact(orbits) => Aid::Time(orbits.time),
        }
    }

    fn orbital_bytes(&self) -> Option<&[u8]> {
        match self {
            Self::Artifact(orbits) if !orbits.frame.is_empty() => {
                Some(&orbits.data[orbits.frame.clone()])
            }
            _ => None,
        }
    }
}

impl Aiding {
    fn available(&self) -> Result<(), SubmitError> {
        if self.incomplete {
            Err(SubmitError::Io)
        } else if self.pending.is_some() {
            Err(SubmitError::Busy)
        } else {
            Ok(())
        }
    }

    pub(super) fn begin(
        &mut self,
        aid: Aid,
        now_us: u64,
        deadline: Instant,
    ) -> Result<(), SubmitError> {
        self.available()?;
        aid.validate(now_us)?;
        if deadline <= Instant::now() {
            return Err(SubmitError::Expired);
        }
        self.pending = Some(Transfer::new(Source::Seed(aid), now_us, deadline, deadline)?);
        Ok(())
    }

    pub(super) fn begin_artifact(
        &mut self,
        artifact: Artifact,
        time: TimeAid,
        now_us: u64,
        deadline: Instant,
    ) -> Result<(), SubmitError> {
        self.available()?;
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
            Product::Predicted => Some(artifact::current_day(time, now_us, Duration::ZERO)?),
        };
        // Validate the entire immutable allocation before the first UART write.
        artifact::validate(&artifact.data, artifact.product, date)?;
        let orbits = Orbits {
            time,
            data: artifact.data,
            frame: 0..0,
            date,
        };
        self.pending = Some(Transfer::new(
            Source::Artifact(orbits),
            now_us,
            deadline,
            (now + FRAME_WRITE_BUDGET).min(deadline),
        )?);
        Ok(())
    }

    pub(super) fn advance(
        &mut self,
        io: &mut impl Write,
        baud: u32,
        now: Instant,
        now_us: u64,
    ) -> Result<Progress, DriverError> {
        let Some(pending) = self.pending.as_mut() else {
            return Ok(Progress::Idle);
        };
        if now >= pending.frame_deadline {
            let partial = pending.partial();
            self.pending = None;
            // A truncated outbound UBX frame makes subsequent configuration
            // traffic unsafe. The HAL must retire/quarantine the transport.
            self.incomplete |= partial;
            return if partial {
                Err(DriverError::Io)
            } else {
                Ok(Progress::Complete(Ok(Outcome::TimedOut)))
            };
        }
        let progress = pending.advance(io, &mut self.queued_until, baud, now, now_us);
        if matches!(progress, Ok(Progress::Complete(_))) {
            self.pending = None;
        }
        progress
    }

    pub(super) fn cancel(&mut self) -> Result<(), DriverError> {
        if let Some(pending) = self.pending.take() {
            self.incomplete |= pending.partial();
        }
        if self.incomplete {
            Err(DriverError::Io)
        } else {
            Ok(())
        }
    }
}

impl Transfer {
    fn new(
        source: Source,
        now_us: u64,
        deadline: Instant,
        frame_deadline: Instant,
    ) -> Result<Self, SubmitError> {
        Ok(Self {
            initial: encode(source.aid(), now_us, Duration::ZERO)?,
            source,
            written: 0,
            deadline,
            frame_deadline,
            wait_until: None,
        })
    }

    fn partial(&self) -> bool {
        let bytes = self.source.orbital_bytes().unwrap_or(&*self.initial);
        self.written != 0 && self.written < bytes.len()
    }

    fn advance(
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
            let orbital = self.source.orbital_bytes();
            let length = orbital.map_or(self.initial.len(), |bytes| bytes.len());
            let backlog =
                queued_until.map_or(Duration::ZERO, |until| until.saturating_duration_since(now));
            let transport = self
                .frame_deadline
                .duration_since(now)
                .saturating_add(backlog)
                .saturating_add(wire_time(length, baud));
            if let Source::Artifact(orbits) = &self.source {
                if let Some(date) = orbits.date {
                    match artifact::current_day(orbits.time, now_us, transport) {
                        Ok(selected) if date == selected => {}
                        Ok(_) => return Ok(Progress::Complete(Err(SubmitError::Expired))),
                        Err(error) => return Ok(Progress::Complete(Err(error))),
                    }
                }
            }
            // Regenerate local seeds until the first successful write.
            // A partially accepted frame must retain its exact bytes.
            if orbital.is_none() {
                self.initial = match encode(self.source.aid(), now_us, transport) {
                    Ok(initial) => initial,
                    Err(error) => return Ok(Progress::Complete(Err(error))),
                };
            }
        }
        let bytes = self.source.orbital_bytes().unwrap_or(&*self.initial);
        if !write_frame(io, bytes, &mut self.written, queued_until, baud, now)? {
            return Ok(if matches!(self.source, Source::Artifact(_)) {
                Progress::WritingUntil(self.frame_deadline)
            } else {
                Progress::Writing
            });
        }
        if let Source::Artifact(orbits) = &mut self.source {
            if let Some(next) = artifact::next_selected(&orbits.data, orbits.frame.end, orbits.date) {
                orbits.frame = next;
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
                return Ok(Progress::WaitingUntil(until));
            }
        }
        // MGA ACK prefixes cannot identify a transaction unambiguously.
        Ok(Progress::Complete(Ok(Outcome::Unconfirmed)))
    }
}

/// Attempt one write, retaining the exact frame after the first accepted byte.
pub(super) fn write_frame(
    io: &mut impl Write,
    frame: &[u8],
    written: &mut usize,
    queued_until: &mut Option<Instant>,
    baud: u32,
    now: Instant,
) -> Result<bool, DriverError> {
    match io.write(&frame[*written..]) {
        Ok(0) => return Err(DriverError::Io),
        Ok(count) if count <= frame.len() - *written => {
            *written += count;
            *queued_until = Some(
                queued_until
                    .unwrap_or(now)
                    .max(now)
                    .checked_add(wire_time(count, baud))
                    .ok_or(DriverError::Io)?,
            );
        }
        Ok(_) => return Err(DriverError::Io),
        Err(error) if matches!(error.kind(), ErrorKind::WouldBlock | ErrorKind::Interrupted) => {}
        Err(_) => return Err(DriverError::Io),
    }
    Ok(*written == frame.len())
}

pub(super) fn wire_time(bytes: usize, baud: u32) -> Duration {
    Duration::from_nanos((bytes as u64 * 10 * 1_000_000_000).div_ceil(u64::from(baud.max(1))))
}

pub(super) fn ceil_micros(duration: Duration) -> Option<u64> {
    duration
        .as_secs()
        .checked_mul(1_000_000)?
        .checked_add(u64::from(duration.subsec_nanos().div_ceil(1_000)))
}

pub(super) fn encode(
    aid: Aid,
    now_us: u64,
    transport: Duration,
) -> Result<ubx::Command, SubmitError> {
    let latest_us = ceil_micros(transport)
        .and_then(|delay| now_us.checked_add(delay))
        .ok_or(SubmitError::InvalidInput)?;
    // Freshness and uncertainty must hold through the latest claimed receipt,
    // including partial-write scheduling and complete 8N1 serialization. Each
    // branch validates that receipt while calculating its widened accuracy.
    let command = match aid {
        Aid::Time(time) => {
            let (_, uncertainty) = time.at(latest_us)?;
            let (unix_ms, _) = time.at(now_us)?;
            let unix_ms = u64::try_from(unix_ms).map_err(|_| SubmitError::InvalidInput)?;
            let accuracy = uncertainty
                .checked_add(transport)
                .and_then(|accuracy| accuracy.checked_add(Duration::from_millis(1)))
                .ok_or(SubmitError::InvalidInput)?;
            ubx::initial_time(Duration::from_millis(unix_ms), accuracy)
        }
        Aid::Position(position) => ubx::initial_position(
            position.latitude_deg,
            position.longitude_deg,
            position.altitude_m,
            position.accuracy_at(latest_us)?,
        ),
    };
    command.map_err(|_| SubmitError::InvalidInput)
}
