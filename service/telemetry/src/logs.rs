//! Bounded delivery of capability-owned Protobuf records and native log bytes.
use crate::publication::Publisher;
use std::io::{self, Read, Write};
use std::time::{Duration, Instant};

/// A producer owns its typed observations. Composition injects the destination;
/// admission, retention, encoding and delivery belong to the sink's owner.
/// `source_failed` must retain a terminal fault independently of queue space.
pub trait Sink<T> {
    /// Offer a typed record to the selected logging owner.
    fn record(&mut self, value: T);
    /// Notify the sink that the record source has failed.
    fn source_failed(&mut self);
}

impl<T, S: Sink<T>> Sink<T> for Option<S> {
    fn record(&mut self, value: T) {
        if let Some(sink) = self {
            sink.record(value);
        }
    }
    fn source_failed(&mut self) {
        if let Some(sink) = self {
            sink.source_failed();
        }
    }
}

impl<T: Copy, A: Sink<T>, B: Sink<T>> Sink<T> for (A, B) {
    fn record(&mut self, value: T) {
        self.0.record(value);
        self.1.record(value);
    }
    fn source_failed(&mut self) {
        self.0.source_failed();
        self.1.source_failed();
    }
}

/// Intentionally disabled logging needs no storage or execution owner.
pub struct Disabled;
impl<T> Sink<T> for Disabled {
    fn record(&mut self, _: T) {}
    fn source_failed(&mut self) {}
}

/// Capability-defined bounded encoding. The producer passes a typed value;
/// only the delivery owner invokes the encoder after frame admission.
pub trait ProtoLog {
    /// Stable schema name used to identify the encoded typed record.
    const SCHEMA: &'static str;
    /// Encode the record into caller-owned storage and return the written byte count.
    fn encode(&self, output: &mut [u8]) -> io::Result<usize>;
}

#[cfg(feature = "queued-logs")]
mod queued;
#[cfg(feature = "queued-logs")]
pub use queued::{channel, Producer, Source, Status};

#[cfg(feature = "persistent-logs")]
pub mod journal;
#[cfg(feature = "persistent-logs")]
pub mod persistent;

pub mod archive_wire;

const MAGIC: &[u8; 4] = b"NXL1";
const HEADER: usize = 16;
const MAX_SCHEMA: usize = 63;
/// Maximum native syslog bytes per multiplexed log chunk.
pub const SYSLOG_CHUNK_BYTES: usize = 96;
const WRITE_TIMEOUT: Duration = Duration::from_secs(3);

/// Framing distinguishes opaque capability-owned Protobuf from native log
/// fragments. The latter have unknown native overwrite loss.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Kind {
    /// Typed Protobuf log record.
    Protobuf,
    /// Native syslog byte-stream fragment.
    Syslog,
}

/// An owned, fixed-capacity transport frame. The encoder writes directly to
/// its payload storage after admission; no intermediate byte queue is needed.
pub struct Frame<const N: usize> {
    bytes: [u8; N],
    len: usize,
}

fn valid_schema(schema: &[u8]) -> bool {
    !schema.is_empty()
        && schema.len() <= MAX_SCHEMA
        && schema
            .iter()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_'))
}

impl<const N: usize> Frame<N> {
    /// Validate and copy an encoded log frame into bounded storage.
    pub fn from_bytes(bytes: &[u8]) -> io::Result<Self> {
        decode(bytes)?;
        let mut frame = Self {
            bytes: [0; N],
            len: bytes.len(),
        };
        frame
            .bytes
            .get_mut(..bytes.len())
            .ok_or(io::ErrorKind::InvalidInput)?
            .copy_from_slice(bytes);
        Ok(frame)
    }

    fn build(
        kind: Kind,
        sequence: u64,
        schema: &str,
        encode: impl FnOnce(&mut [u8]) -> io::Result<Option<usize>>,
    ) -> io::Result<Option<Self>> {
        let schema = schema.as_bytes();
        if (kind == Kind::Protobuf && !valid_schema(schema))
            || (kind == Kind::Syslog && !schema.is_empty())
        {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        let start = HEADER + schema.len();
        let mut frame = Self {
            bytes: [0; N],
            len: 0,
        };
        let payload = frame
            .bytes
            .get_mut(start..)
            .ok_or(io::ErrorKind::InvalidInput)?;
        let max = payload.len().min(u16::MAX as usize);
        let Some(count) = encode(&mut payload[..max])? else {
            return Ok(None);
        };
        if count > max || kind == Kind::Syslog && !(1..=SYSLOG_CHUNK_BYTES).contains(&count) {
            return Err(io::ErrorKind::InvalidData.into());
        }
        frame.bytes[..4].copy_from_slice(MAGIC);
        frame.bytes[4] = match kind {
            Kind::Protobuf => 1,
            Kind::Syslog => 2,
        };
        frame.bytes[5] = schema.len() as u8;
        frame.bytes[6..8].copy_from_slice(&(count as u16).to_le_bytes());
        frame.bytes[8..HEADER].copy_from_slice(&sequence.to_le_bytes());
        frame.bytes[HEADER..start].copy_from_slice(schema);
        frame.len = start + count;
        Ok(Some(frame))
    }
}

impl<const N: usize> AsRef<[u8]> for Frame<N> {
    fn as_ref(&self) -> &[u8] {
        &self.bytes[..self.len]
    }
}

/// One ordered stream for both log classes. Reuse the existing publisher's
/// immutable frame and partial-write state. Admission is deferred until idle.
/// The caller selects the route and drives `service` on its existing owner.
pub struct Stream<const N: usize> {
    publication: Publisher<(), Frame<N>>,
    sequence: u64,
}

impl<const N: usize> Default for Stream<N> {
    fn default() -> Self {
        Self {
            publication: Publisher::default(),
            sequence: 0,
        }
    }
}

impl<const N: usize> Stream<N> {
    /// Create a log stream using the supplied initial sequence.
    pub fn starting_at(sequence: u64) -> Self {
        Self {
            publication: Publisher::default(),
            sequence,
        }
    }

    /// Whether an immutable encoded frame remains pending on the transport.
    pub fn in_flight(&self) -> bool {
        self.publication.in_flight()
    }

    /// Discard a partial frame only after its stream is retired. The sequence
    /// remains spent so the next recipient can detect a delivery gap.
    pub fn reset_stream(&mut self) {
        self.publication.reset_stream();
    }

    /// On an authenticated replacement transport, replay an incomplete frame
    /// from its beginning with the original sequence. A peer may have received
    /// that whole frame before a failed flush, so duplicate receipts are possible.
    pub fn restart_stream(&mut self, now: Instant) -> io::Result<()> {
        let deadline = now
            .checked_add(WRITE_TIMEOUT)
            .ok_or(io::ErrorKind::InvalidInput)?;
        self.publication.restart_stream(deadline);
        Ok(())
    }

    /// Admit a typed Protobuf record for bounded log-frame delivery.
    pub fn offer_proto(
        &mut self,
        now: Instant,
        schema: &str,
        encode: impl FnOnce(&mut [u8]) -> io::Result<Option<usize>>,
    ) -> io::Result<bool> {
        self.offer(now, Kind::Protobuf, schema, encode)
    }

    /// Only read native bytes after admission, once, into the same retained
    /// frame. Empty and would-block reads expend no stream sequence.
    pub fn offer_syslog(
        &mut self,
        now: Instant,
        read: impl FnOnce(&mut [u8]) -> io::Result<usize>,
    ) -> io::Result<bool> {
        self.offer(now, Kind::Syslog, "", |payload| {
            let limit = payload.len().min(SYSLOG_CHUNK_BYTES);
            if limit == 0 {
                return Err(io::ErrorKind::InvalidInput.into());
            }
            match read(&mut payload[..limit]) {
                Ok(0) => Ok(None),
                Ok(count) if count <= limit => Ok(Some(count)),
                Ok(_) => Err(io::ErrorKind::InvalidData.into()),
                Err(error)
                    if matches!(
                        error.kind(),
                        io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted
                    ) =>
                {
                    Ok(None)
                }
                Err(error) => Err(error),
            }
        })
    }

    fn offer(
        &mut self,
        now: Instant,
        kind: Kind,
        schema: &str,
        encode: impl FnOnce(&mut [u8]) -> io::Result<Option<usize>>,
    ) -> io::Result<bool> {
        let sequence = self.sequence;
        let deadline = now
            .checked_add(WRITE_TIMEOUT)
            .ok_or(io::ErrorKind::InvalidInput)?;
        let admitted = self
            .publication
            .try_frame(deadline, || Frame::build(kind, sequence, schema, encode))?;
        if admitted {
            self.sequence = self.sequence.wrapping_add(1);
        }
        Ok(admitted)
    }

    /// At most one write and flush. The stream must be nonblocking. On error
    /// retire the connection before `reset_stream`; never send an old suffix.
    pub fn service(&mut self, output: &mut impl Write, now: Instant) -> io::Result<bool> {
        self.publication.service(output, now, now, |_| {
            unreachable!("log stream has no waiting sample")
        })
    }
}

/// Borrowed complete record delivered to a gateway or local archive reader.
#[derive(Debug, Eq, PartialEq)]
pub struct Record<'a> {
    /// Wire record kind identifying its encoding.
    pub kind: Kind,
    /// Log-stream sequence number.
    pub sequence: u64,
    /// Producer schema name, when the record is typed.
    pub schema: &'a str,
    /// Borrowed record payload bytes.
    pub payload: &'a [u8],
}

fn frame_length(header: &[u8]) -> io::Result<usize> {
    if header.len() < HEADER || &header[..4] != MAGIC {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let schema = usize::from(header[5]);
    let payload = usize::from(u16::from_le_bytes([header[6], header[7]]));
    match header[4] {
        1 if (1..=MAX_SCHEMA).contains(&schema) => {}
        2 if schema == 0 && (1..=SYSLOG_CHUNK_BYTES).contains(&payload) => {}
        _ => return Err(io::ErrorKind::InvalidData.into()),
    }
    Ok(HEADER + schema + payload)
}

/// Validate a complete multiplexed log frame and borrow its fields.
pub fn decode(bytes: &[u8]) -> io::Result<Record<'_>> {
    let length = frame_length(bytes)?;
    if bytes.len() != length {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let schema_end = HEADER + usize::from(bytes[5]);
    let schema = &bytes[HEADER..schema_end];
    let kind = if bytes[4] == 1 {
        if !valid_schema(schema) {
            return Err(io::ErrorKind::InvalidData.into());
        }
        Kind::Protobuf
    } else {
        Kind::Syslog
    };
    Ok(Record {
        kind,
        sequence: u64::from_le_bytes(bytes[8..HEADER].try_into().unwrap()),
        schema: std::str::from_utf8(schema).map_err(|_| io::ErrorKind::InvalidData)?,
        payload: &bytes[schema_end..],
    })
}

/// Read one complete frame from a blocking, already authenticated stream into
/// caller-owned bounded storage. EOF inside a frame is an error and the suffix
/// cannot be combined with a later connection. No allocation based on input.
pub fn read_frame<'a>(input: &mut impl Read, buffer: &'a mut [u8]) -> io::Result<Option<&'a [u8]>> {
    let header = buffer
        .get_mut(..HEADER)
        .ok_or(io::ErrorKind::InvalidInput)?;
    loop {
        match input.read(&mut header[..1]) {
            Ok(0) => return Ok(None),
            Ok(1) => break,
            Ok(_) => return Err(io::ErrorKind::InvalidData.into()),
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(error) => return Err(error),
        }
    }
    input.read_exact(&mut header[1..])?;
    let length = frame_length(header)?;
    let frame = buffer.get_mut(..length).ok_or(io::ErrorKind::InvalidData)?;
    input.read_exact(&mut frame[HEADER..])?;
    decode(frame)?;
    Ok(Some(frame))
}

/// One native reader and a rate allowance, moved with the telemetry endpoints.
/// No payload is retained here: an admitted chunk enters the destination's
/// existing frame slot. Sequence counts accepted chunks, not native records.
pub struct SystemLogs<R> {
    source: Option<R>,
    interval: Duration,
    next: Instant,
    sequence: u64,
}

impl<R: Read> SystemLogs<R> {
    /// Create a rate-limited system-log source with optional native reader.
    pub fn new(source: Option<R>, now: Instant, interval: Duration) -> io::Result<Self> {
        if interval.is_zero() || now.checked_add(interval).is_none() {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        Ok(Self {
            source,
            interval,
            next: now,
            sequence: 0,
        })
    }

    /// Return the next scheduled source-read attempt, if configured.
    pub fn next_attempt(&self) -> Option<Instant> {
        self.source.as_ref().map(|_| self.next)
    }

    /// At most one admission attempt per configured interval, including an empty or busy
    /// destination. The caller chooses one ready transport; its closure reads
    /// only after admission. No catch-up burst follows inactivity.
    pub fn service(
        &mut self,
        offer: impl FnOnce(Instant, u64, &mut R) -> io::Result<bool>,
    ) -> io::Result<()> {
        self.service_with_clock(Instant::now, offer)
    }

    fn service_with_clock(
        &mut self,
        mut clock: impl FnMut() -> Instant,
        offer: impl FnOnce(Instant, u64, &mut R) -> io::Result<bool>,
    ) -> io::Result<()> {
        let now = clock();
        let Some(source) = self.source.as_mut().filter(|_| now >= self.next) else {
            return Ok(());
        };
        let result = offer(now, self.sequence, source);
        // Start the next allowance after this attempt finishes. Preemption or
        // work earlier in the owner turn cannot accumulate back-to-back reads.
        self.next = clock()
            .checked_add(self.interval)
            .ok_or(io::ErrorKind::InvalidInput)?;
        if result? {
            self.sequence = self.sequence.wrapping_add(1);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const DRAIN_INTERVAL: Duration = Duration::from_millis(100);

    #[test]
    fn mixed_records_share_one_slot_and_replay_whole_frames_on_reconnect() {
        let now = Instant::now();
        let mut stream = Stream::<128>::default();
        assert!(stream
            .offer_proto(now, "fixture.Voltage", |out| {
                out[..2].copy_from_slice(&[0x08, 42]);
                Ok(Some(2))
            })
            .unwrap());
        assert!(!stream
            .offer_syslog(now, |_| panic!("occupied frame"))
            .unwrap());
        let mut prefix = [0; 5];
        assert!(!stream.service(&mut prefix.as_mut_slice(), now).unwrap());
        stream
            .restart_stream(now + Duration::from_secs(10))
            .unwrap();
        let later = now + Duration::from_secs(10);
        let mut received = Vec::new();
        assert!(stream.service(&mut received, later).unwrap());
        assert!(stream
            .offer_syslog(later, |out| {
                out[..4].copy_from_slice(&[0, 0xff, b'\n', 0xc3]);
                Ok(4)
            })
            .unwrap());
        assert!(stream.service(&mut received, later).unwrap());
        let mut input = received.as_slice();
        let mut scratch = [0; 128];
        let record = decode(read_frame(&mut input, &mut scratch).unwrap().unwrap()).unwrap();
        assert_eq!(
            record,
            Record {
                kind: Kind::Protobuf,
                sequence: 0,
                schema: "fixture.Voltage",
                payload: &[0x08, 42]
            }
        );
        let record = decode(read_frame(&mut input, &mut scratch).unwrap().unwrap()).unwrap();
        assert_eq!(
            record,
            Record {
                kind: Kind::Syslog,
                sequence: 1,
                schema: "",
                payload: &[0, 0xff, b'\n', 0xc3]
            }
        );
        assert!(read_frame(&mut input, &mut scratch).unwrap().is_none());
        assert_eq!(
            read_frame(&mut prefix.as_slice(), &mut scratch)
                .unwrap_err()
                .kind(),
            io::ErrorKind::UnexpectedEof
        );
        assert_eq!(
            read_frame(&mut received.as_slice(), &mut [0; HEADER])
                .unwrap_err()
                .kind(),
            io::ErrorKind::InvalidData
        );
    }

    #[test]
    fn admission_empty_and_backpressure_share_the_same_allowance() {
        let now = Instant::now();
        let mut logs = SystemLogs::new(Some(&b"native bytes"[..]), now, DRAIN_INTERVAL).unwrap();
        let mut calls = 0;
        let mut offer = |_, sequence, source: &mut &[u8]| {
            calls += 1;
            assert_eq!(sequence, 0);
            if calls == 1 {
                return Ok(false); // Busy transport must not consume bytes.
            }
            let mut bytes = [0; 12];
            assert_eq!(source.read(&mut bytes)?, 12);
            assert_eq!(&bytes, b"native bytes");
            Ok(true)
        };
        logs.service_with_clock(|| now, &mut offer).unwrap();
        logs.service_with_clock(
            || now + DRAIN_INTERVAL - Duration::from_nanos(1),
            &mut offer,
        )
        .unwrap();
        logs.service_with_clock(|| now + DRAIN_INTERVAL, &mut offer)
            .unwrap();
        assert_eq!(calls, 2);
        assert_eq!(logs.sequence, 1);

        // A long offline period earns one attempt, never accumulated credits.
        let later = now + Duration::from_secs(60);
        logs.service_with_clock(
            || later,
            |_, sequence, _| {
                assert_eq!(sequence, 1);
                Ok(false)
            },
        )
        .unwrap();
        logs.service_with_clock(
            || later,
            |_, _, _| panic!("must wait for the next allowance"),
        )
        .unwrap();
        logs.service_with_clock(
            || later + DRAIN_INTERVAL,
            |_, sequence, _| {
                assert_eq!(sequence, 1);
                Ok(true)
            },
        )
        .unwrap();
        assert_eq!(logs.sequence, 2);
    }

    #[test]
    fn unbound_source_does_no_work_and_source_error_keeps_its_cause() {
        let now = Instant::now();
        SystemLogs::<&[u8]>::new(None, now, DRAIN_INTERVAL)
            .unwrap()
            .service_with_clock(|| now, |_, _, _| panic!("unbound reader"))
            .unwrap();
        let mut logs = SystemLogs::new(Some(&b""[..]), now, DRAIN_INTERVAL).unwrap();
        let error = logs
            .service_with_clock(|| now, |_, _, _| Err(io::Error::from_raw_os_error(5)))
            .unwrap_err();
        assert_eq!(error.raw_os_error(), Some(5));
        assert_eq!(logs.sequence, 0);
    }

    #[test]
    fn a_preempted_attempt_cannot_spend_the_next_allowance() {
        let start = Instant::now();
        let finish = start + Duration::from_millis(250);
        let mut logs = SystemLogs::new(Some(&b""[..]), start, DRAIN_INTERVAL).unwrap();
        let mut clock = [start, finish].into_iter();
        logs.service_with_clock(
            || clock.next().unwrap(),
            |now, _, _| {
                assert_eq!(now, start);
                Ok(true)
            },
        )
        .unwrap();
        logs.service_with_clock(|| finish, |_, _, _| panic!("preemption is not credit"))
            .unwrap();
        logs.service_with_clock(
            || finish + DRAIN_INTERVAL,
            |now, sequence, _| {
                assert_eq!(now, finish + DRAIN_INTERVAL);
                assert_eq!(sequence, 1);
                Ok(true)
            },
        )
        .unwrap();
    }
}
