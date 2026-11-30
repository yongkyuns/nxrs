//! Bounded seed/artifact writes, advanced by the existing UART owner.
use crate::{artifact, ubx, DriverError};
use peripheral::gnss::aiding::{Aid, Artifact, Outcome, Progress, SubmitError, TimeAid};
use std::{
    io::{ErrorKind, Write},
    time::{Duration, Instant},
};

#[derive(Default)]
pub(super) struct Aiding {
    pending: Option<Pending>,
    // Account for earlier accepted writes still serializing at the configured
    // baud. The transport must be the sole owner of an unthrottled 8N1 UART.
    queued_until: Option<Instant>,
    incomplete: bool,
}

enum Pending {
    Seed(Seed),
    Artifact(artifact::Transfer),
}

struct Seed {
    aid: Aid,
    frame: ubx::Command,
    written: usize,
    deadline: Instant,
}

impl Pending {
    fn deadline(&self) -> Instant {
        match self {
            Self::Seed(seed) => seed.deadline,
            Self::Artifact(artifact) => artifact.deadline(),
        }
    }

    fn partial(&self) -> bool {
        match self {
            Self::Seed(seed) => seed.written != 0 && seed.written < seed.frame.len(),
            Self::Artifact(artifact) => artifact.partial(),
        }
    }
}

impl Aiding {
    pub(super) fn begin(
        &mut self,
        aid: Aid,
        now_us: u64,
        deadline: Instant,
    ) -> Result<(), SubmitError> {
        if self.incomplete {
            return Err(SubmitError::Io);
        }
        if self.pending.is_some() {
            return Err(SubmitError::Busy);
        }
        aid.validate(now_us)?;
        if deadline <= Instant::now() {
            return Err(SubmitError::Expired);
        }
        self.pending = Some(Pending::Seed(Seed {
            aid,
            frame: encode(aid, now_us, Duration::ZERO)?,
            written: 0,
            deadline,
        }));
        Ok(())
    }

    pub(super) fn begin_artifact(
        &mut self,
        artifact: Artifact,
        time: TimeAid,
        now_us: u64,
        deadline: Instant,
    ) -> Result<(), SubmitError> {
        if self.incomplete {
            return Err(SubmitError::Io);
        }
        if self.pending.is_some() {
            return Err(SubmitError::Busy);
        }
        self.pending = Some(Pending::Artifact(artifact::Transfer::new(
            artifact, time, now_us, deadline,
        )?));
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
        if now >= pending.deadline() {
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
        let progress = match pending {
            Pending::Seed(seed) => {
                advance_seed(seed, io, &mut self.queued_until, baud, now, now_us)
            }
            Pending::Artifact(artifact) => {
                artifact.advance(io, &mut self.queued_until, baud, now, now_us)
            }
        };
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

fn advance_seed(
    pending: &mut Seed,
    io: &mut impl Write,
    queued_until: &mut Option<Instant>,
    baud: u32,
    now: Instant,
    now_us: u64,
) -> Result<Progress, DriverError> {
    if pending.written == 0 {
        // Regenerate up to the first successful write. Once a prefix is on
        // the wire, the rest of that frame must remain unchanged.
        let backlog =
            queued_until.map_or(Duration::ZERO, |until| until.saturating_duration_since(now));
        let transport = pending
            .deadline
            .duration_since(now)
            .saturating_add(backlog)
            .saturating_add(wire_time(pending.frame.len(), baud));
        pending.frame = match encode(pending.aid, now_us, transport) {
            Ok(frame) => frame,
            Err(error) => return Ok(Progress::Complete(Err(error))),
        };
    }
    if !write_frame(
        io,
        &pending.frame,
        &mut pending.written,
        queued_until,
        baud,
        now,
    )? {
        return Ok(Progress::Writing);
    }
    // MGA ACKs contain no transaction identity. A delayed ACK from an
    // earlier command/session cannot safely confirm this write.
    Ok(Progress::Complete(Ok(Outcome::Unconfirmed)))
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
