//! Bounded, portable multipart MJPEG session writing.
mod server;
pub use server::{CompletedFrame, Failure, HttpSession, Options, Progress, Server, ServerStats};

use camera::{Frame, PixelFormat};
use crate::wire::{AudioBlock, MicrophoneState, AUDIO_TYPE, BLOCK_BYTES, MICROPHONE_STATE_TYPE};
use core::fmt;
use std::io::{self, Write};

const RESPONSE: &[u8] = b"HTTP/1.1 200 OK\r\nContent-Type: multipart/x-mixed-replace; boundary=nxrs-frame\r\nCache-Control: no-cache\r\nConnection: close\r\n\r\n";
const AV_RESPONSE: &[u8] = b"HTTP/1.1 200 OK\r\nContent-Type: multipart/x-mixed-replace; boundary=nxrs-frame\r\nX-Nxrs-AV: 1\r\nCache-Control: no-cache\r\nConnection: close\r\n\r\n";
const CONTROLLED_AV_RESPONSE: &[u8] = b"HTTP/1.1 200 OK\r\nContent-Type: multipart/x-mixed-replace; boundary=nxrs-frame\r\nX-Nxrs-AV: 2\r\nCache-Control: no-cache\r\nConnection: close\r\n\r\n";
const MAX_WRITE_CALLS: u8 = 8;
// Fit one full camera write budget into a single TLS application record.
const WRITE_BATCH_BYTES: usize = 4096;
const PART_PREFIX: &[u8] = b"--nxrs-frame\r\nContent-Type: image/jpeg\r\nContent-Length: ";
const SEQUENCE_PREFIX: &[u8] = b"\r\nX-Sequence: ";
const CAPTURE_PREFIX: &[u8] = b"\r\nX-Capture-Ms: ";
const PART_END: &[u8] = b"\r\n\r\n";
const PART_TAIL: &[u8] = b"\r\n";
/// Maximum accepted metadata payload bytes for one multipart response.
pub const MAX_METADATA_BYTES: usize = 4096;
pub(crate) const HEADER_CAPACITY: usize = MAX_METADATA_BYTES + 384;
/// Borrowed versioned metadata associated with an offered media frame.
#[derive(Clone, Copy)]
pub struct Metadata<'a> {
    /// Metadata revision identifying its publication.
    pub revision: u64,
    /// MIME content type of metadata.
    pub content_type: &'static str,
    /// Metadata bytes to transmit.
    pub bytes: &'a [u8],
}

/// Cumulative counters for one multipart session.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SessionStats {
    /// Number of accepted frame offers.
    pub accepted: u64,
    /// Number of frames completely written to the transport.
    pub completed: u64,
    /// Offers rejected because output was busy.
    pub busy: u64,
    /// Number of skipped frames.
    pub skipped: u64,
    /// Bytes accepted by the transport writer.
    pub bytes_written: u64,
    /// Number of session failures.
    pub failures: u64,
}

/// Reason a proposed media part failed validation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RejectReason {
    /// The offered image is not JPEG.
    NotJpeg,
    /// The frame dimensions are invalid.
    InvalidDimensions,
    /// Payload length differs from the declared length.
    LengthMismatch,
    /// The payload exceeds the configured storage capacity.
    TooLarge,
    /// JPEG marker validation failed.
    InvalidMarkers,
    /// The supplied metadata is invalid or exceeds its size limit.
    InvalidMetadata,
    /// The supplied audio block is invalid.
    InvalidAudio,
}

/// Outcome of offering a frame to the multipart writer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OfferResult {
    /// The frame was admitted into the bounded multipart output buffer.
    Accepted,
    /// The writer retains output and cannot accept another frame.
    Busy,
    /// The part failed validation for the specified reason.
    Rejected(RejectReason),
    /// The session is closed.
    Closed,
}

/// Terminal error of the multipart response writer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SessionError {
    /// The session has already closed.
    Closed,
    /// The response or frame was not completely sent before its deadline.
    DeadlineExpired,
    /// The supplied owner clock moved backwards.
    ClockWentBackwards,
    /// The writer accepted zero bytes during a pending write.
    WriteZero,
    /// The transport returned a fatal write error.
    Write(io::ErrorKind),
    /// The writer reported a count greater than the supplied bytes.
    InvalidWriteCount,
}

impl fmt::Display for SessionError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{self:?}")
    }
}

impl std::error::Error for SessionError {}

/// Progress of one bounded multipart write poll.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PollProgress {
    /// Number of transport write calls made by this poll.
    pub calls: u8,
    /// Bytes accepted by the transport writer during the poll.
    pub bytes: usize,
    /// Whether the response is ready to admit another part.
    pub ready: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum State {
    Response(usize),
    Ready,
    PartHeader { position: usize, length: usize },
    Payload { position: usize, length: usize },
    SmallPart { position: usize, length: usize },
    Tail(usize),
    Closed,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum AudioMode {
    Disabled,
    Legacy,
    Controlled,
}

/// One-client multipart MJPEG output state. The caller owns scheduling, the
/// monotonic clock, and the writer's socket/nonblocking policy.
pub struct MjpegSession<W, B> {
    writer: W,
    buffer: B,
    state: State,
    part_header: Box<[u8]>,
    audio: AudioMode,
    payload_len: usize,
    deadline_ms: Option<u64>,
    timeout_ms: u64,
    last_now_ms: u64,
    stats: SessionStats,
}

impl<W: Write, B: AsRef<[u8]> + AsMut<[u8]>> MjpegSession<W, B> {
    /// Queue the HTTP response immediately. Its header has the same bounded
    /// send deadline as a frame, measured from `now_ms`.
    pub fn new(writer: W, buffer: B, now_ms: u64, send_deadline_ms: u64) -> Self {
        Self::with_header(
            writer,
            buffer,
            vec![0; HEADER_CAPACITY].into_boxed_slice(),
            now_ms,
            send_deadline_ms,
            AudioMode::Disabled,
        )
    }
    fn with_header(
        writer: W,
        buffer: B,
        part_header: Box<[u8]>,
        now_ms: u64,
        send_deadline_ms: u64,
        audio: AudioMode,
    ) -> Self {
        Self {
            writer,
            buffer,
            state: State::Response(0),
            part_header,
            audio,
            payload_len: 0,
            deadline_ms: Some(now_ms.saturating_add(send_deadline_ms)),
            timeout_ms: send_deadline_ms,
            last_now_ms: now_ms,
            stats: SessionStats::default(),
        }
    }

    /// Return the current session counters.
    pub fn stats(&self) -> SessionStats {
        self.stats
    }

    /// Copy a valid JPEG into the single owned frame buffer only while ready.
    /// Busy/rejected offers are skipped; the caller may offer its latest frame
    /// after the current part has completed.
    pub fn offer(&mut self, frame: Frame<'_>, now_ms: u64) -> OfferResult {
        self.offer_with_metadata(frame, now_ms, None)
    }
    /// Offer a frame and optional metadata for bounded admission; a busy session retains its
    /// current output.
    pub fn offer_with_metadata(
        &mut self,
        frame: Frame<'_>,
        now_ms: u64,
        metadata: Option<Metadata<'_>>,
    ) -> OfferResult {
        if let Some(result) = self.offer_status(now_ms) {
            return result;
        }
        let reason = if metadata.is_some_and(|m| {
            m.bytes.len() > MAX_METADATA_BYTES
                || m.content_type.len() > 80
                || m.content_type.is_empty()
                || !m
                    .content_type
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"/.-+".contains(&b))
        }) {
            Some(RejectReason::InvalidMetadata)
        } else if frame.capture.format.pixels != PixelFormat::Jpeg {
            Some(RejectReason::NotJpeg)
        } else if frame.capture.format.width == 0 || frame.capture.format.height == 0 {
            Some(RejectReason::InvalidDimensions)
        } else if frame.capture.len != frame.bytes.len() {
            Some(RejectReason::LengthMismatch)
        } else if frame.bytes.len() > self.buffer.as_ref().len() {
            Some(RejectReason::TooLarge)
        } else if frame.bytes.len() < 4
            || frame.bytes[0..2] != [0xff, 0xd8]
            || frame.bytes[frame.bytes.len() - 2..] != [0xff, 0xd9]
        {
            Some(RejectReason::InvalidMarkers)
        } else {
            None
        };
        if let Some(reason) = reason {
            self.stats.skipped = self.stats.skipped.saturating_add(1);
            return OfferResult::Rejected(reason);
        }

        self.buffer.as_mut()[..frame.bytes.len()].copy_from_slice(frame.bytes);
        self.payload_len = frame.bytes.len();
        let mut prefix = 0;
        if let Some(m) = metadata {
            append(
                &mut self.part_header,
                &mut prefix,
                b"--nxrs-frame\r\nContent-Type: ",
            );
            append(
                &mut self.part_header,
                &mut prefix,
                m.content_type.as_bytes(),
            );
            append(&mut self.part_header, &mut prefix, b"\r\nContent-Length: ");
            append_number(&mut self.part_header, &mut prefix, m.bytes.len() as u64);
            append(&mut self.part_header, &mut prefix, PART_END);
            append(&mut self.part_header, &mut prefix, m.bytes);
            append(&mut self.part_header, &mut prefix, PART_TAIL);
        }
        let length = prefix
            + write_part_header(
                &mut self.part_header[prefix..],
                frame.bytes.len(),
                frame.sequence,
                frame.capture.timestamp_ms,
            );
        self.state = State::PartHeader {
            position: 0,
            length,
        };
        self.deadline_ms = Some(now_ms.saturating_add(self.timeout_ms));
        self.stats.accepted = self.stats.accepted.saturating_add(1);
        OfferResult::Accepted
    }

    pub(crate) fn offer_audio(&mut self, block: AudioBlock<'_>, now_ms: u64) -> OfferResult {
        if let Some(result) = self.offer_status(now_ms) {
            return result;
        }
        if self.audio == AudioMode::Disabled || block.stamp.end_sample().is_none() {
            return OfferResult::Rejected(RejectReason::InvalidAudio);
        }

        let mut length = 0;
        let output = &mut self.part_header;
        append(output, &mut length, b"--nxrs-frame\r\nContent-Type: ");
        append(output, &mut length, AUDIO_TYPE.as_bytes());
        append(output, &mut length, b"\r\nContent-Length: ");
        append_number(output, &mut length, BLOCK_BYTES as u64);
        append(output, &mut length, b"\r\nX-First-Sample: ");
        append_number(output, &mut length, block.stamp.first_sample);
        append(output, &mut length, CAPTURE_PREFIX);
        append_number(output, &mut length, block.stamp.capture_ms);
        append(output, &mut length, PART_END);
        append(output, &mut length, block.pcm);
        append(output, &mut length, PART_TAIL);
        self.state = State::SmallPart {
            position: 0,
            length,
        };
        self.deadline_ms = Some(now_ms.saturating_add(self.timeout_ms));
        OfferResult::Accepted
    }

    fn offer_microphone_state(&mut self, state: MicrophoneState, now_ms: u64) -> OfferResult {
        if let Some(result) = self.offer_status(now_ms) {
            return result;
        }
        let body = state.encode();
        let mut length = 0;
        let output = &mut self.part_header;
        append(output, &mut length, b"--nxrs-frame\r\nContent-Type: ");
        append(output, &mut length, MICROPHONE_STATE_TYPE.as_bytes());
        append(output, &mut length, b"\r\nContent-Length: ");
        append_number(output, &mut length, body.len() as u64);
        append(output, &mut length, PART_END);
        append(output, &mut length, &body);
        append(output, &mut length, PART_TAIL);
        self.state = State::SmallPart {
            position: 0,
            length,
        };
        self.deadline_ms = Some(now_ms.saturating_add(self.timeout_ms));
        OfferResult::Accepted
    }

    fn offer_status(&mut self, now_ms: u64) -> Option<OfferResult> {
        if self.state == State::Closed {
            return Some(OfferResult::Closed);
        }
        if self.check_clock(now_ms).is_err() {
            return Some(OfferResult::Closed);
        }
        if self.deadline_ms.is_some_and(|deadline| now_ms >= deadline) {
            let _ = self.fail::<()>(SessionError::DeadlineExpired);
            return Some(OfferResult::Closed);
        }
        if self.state != State::Ready {
            self.stats.busy = self.stats.busy.saturating_add(1);
            self.stats.skipped = self.stats.skipped.saturating_add(1);
            return Some(OfferResult::Busy);
        }
        None
    }

    /// Write at most `byte_budget` bytes and eight calls. `WouldBlock` and
    /// `Interrupted` preserve the pending offset. Timeout or fatal errors close
    /// the session so a partial multipart part is never followed by another.
    pub fn poll(&mut self, now_ms: u64, byte_budget: usize) -> Result<PollProgress, SessionError> {
        self.poll_batch::<WRITE_BATCH_BYTES>(now_ms, byte_budget)
    }

    // Keep the larger stack frame separate from ordinary small-record streams.
    #[inline(never)]
    pub(super) fn poll_batch<const N: usize>(
        &mut self,
        now_ms: u64,
        byte_budget: usize,
    ) -> Result<PollProgress, SessionError> {
        if self.state == State::Closed {
            return Err(SessionError::Closed);
        }
        self.check_clock(now_ms)?;
        if self.deadline_ms.is_some_and(|deadline| now_ms >= deadline) {
            return self.fail(SessionError::DeadlineExpired);
        }

        let mut progress = PollProgress::default();
        // An idle media owner can be polled many times between frames.
        // Avoid touching its batching workspace when no bytes are owed.
        if self.state == State::Ready || byte_budget == 0 {
            progress.ready = self.state == State::Ready;
            return Ok(progress);
        }
        let mut batch = [0u8; N];
        while progress.calls < MAX_WRITE_CALLS && progress.bytes < byte_budget {
            let remaining = (byte_budget - progress.bytes).min(batch.len());
            let length = self.fill_batch(&mut batch[..remaining]);
            if length == 0 {
                break;
            }
            progress.calls += 1;
            match self.writer.write(&batch[..length]) {
                Ok(0) => return self.fail(SessionError::WriteZero),
                Ok(count) if count <= length => {
                    progress.bytes += count;
                    self.stats.bytes_written =
                        self.stats.bytes_written.saturating_add(count as u64);
                    self.advance(count);
                }
                Ok(_) => return self.fail(SessionError::InvalidWriteCount),
                Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => break,
                Err(error) => return self.fail(SessionError::Write(error.kind())),
            }
        }
        progress.ready = self.state == State::Ready;
        Ok(progress)
    }

    /// Consume the session and return the writer, buffer, and retained statistics.
    pub fn into_parts(self) -> (W, B, SessionStats) {
        (self.writer, self.buffer, self.stats)
    }
    pub(crate) fn into_parts_with_header(self) -> (W, B, Box<[u8]>, SessionStats) {
        (self.writer, self.buffer, self.part_header, self.stats)
    }

    pub(crate) fn writer_mut(&mut self) -> &mut W {
        &mut self.writer
    }

    fn segment(&self, state: State) -> Option<(&[u8], usize)> {
        match state {
            State::Response(position) => Some((
                match self.audio {
                    AudioMode::Disabled => RESPONSE,
                    AudioMode::Legacy => AV_RESPONSE,
                    AudioMode::Controlled => CONTROLLED_AV_RESPONSE,
                },
                position,
            )),
            State::PartHeader { position, length } | State::SmallPart { position, length } => {
                Some((&self.part_header[..length], position))
            }
            State::Payload { position, length } => {
                Some((&self.buffer.as_ref()[..length], position))
            }
            State::Tail(position) => Some((PART_TAIL, position)),
            State::Ready | State::Closed => None,
        }
    }

    fn fill_batch(&self, output: &mut [u8]) -> usize {
        // Look ahead without committing offsets, deadlines, or completion stats.
        let mut state = self.state;
        let mut filled = 0;
        while filled < output.len() {
            let Some((segment, position)) = self.segment(state) else {
                break;
            };
            let count = (segment.len() - position).min(output.len() - filled);
            output[filled..filled + count].copy_from_slice(&segment[position..position + count]);
            filled += count;
            state = self.next_state(state, position + count, segment.len());
        }
        filled
    }

    fn advance(&mut self, mut bytes: usize) {
        while bytes > 0 {
            // The writer's count was bounded by fill_batch's pending bytes.
            let (segment, position) = self.segment(self.state).expect("pending write batch");
            let segment_length = segment.len();
            let count = bytes.min(segment_length - position);
            let next = self.next_state(self.state, position + count, segment_length);
            if next == State::Ready {
                if matches!(self.state, State::Tail(_)) {
                    self.stats.completed = self.stats.completed.saturating_add(1);
                }
                self.deadline_ms = None;
            }
            self.state = next;
            bytes -= count;
        }
    }

    fn next_state(&self, state: State, position: usize, segment_length: usize) -> State {
        if position != segment_length {
            return match state {
                State::Response(_) => State::Response(position),
                State::PartHeader { length, .. } => State::PartHeader { position, length },
                State::Payload { length, .. } => State::Payload { position, length },
                State::SmallPart { length, .. } => State::SmallPart { position, length },
                State::Tail(_) => State::Tail(position),
                state => state,
            };
        }
        match state {
            State::Response(_) | State::Tail(_) | State::SmallPart { .. } => State::Ready,
            State::PartHeader { .. } => State::Payload {
                position: 0,
                length: self.payload_len,
            },
            State::Payload { .. } => State::Tail(0),
            state => state,
        }
    }

    fn check_clock(&mut self, now_ms: u64) -> Result<(), SessionError> {
        if now_ms < self.last_now_ms {
            return self.fail(SessionError::ClockWentBackwards);
        }
        self.last_now_ms = now_ms;
        Ok(())
    }

    fn fail<T>(&mut self, error: SessionError) -> Result<T, SessionError> {
        self.state = State::Closed;
        self.deadline_ms = None;
        self.stats.failures = self.stats.failures.saturating_add(1);
        Err(error)
    }
}

fn write_part_header(output: &mut [u8], length: usize, sequence: u64, capture_ms: u64) -> usize {
    let mut cursor = 0;
    append(output, &mut cursor, PART_PREFIX);
    append_number(output, &mut cursor, length as u64);
    append(output, &mut cursor, SEQUENCE_PREFIX);
    append_number(output, &mut cursor, sequence);
    append(output, &mut cursor, CAPTURE_PREFIX);
    append_number(output, &mut cursor, capture_ms);
    append(output, &mut cursor, PART_END);
    cursor
}

fn append(output: &mut [u8], cursor: &mut usize, bytes: &[u8]) {
    let end = *cursor + bytes.len();
    output[*cursor..end].copy_from_slice(bytes);
    *cursor = end;
}

fn append_number(output: &mut [u8], cursor: &mut usize, mut value: u64) {
    let start = *cursor;
    let mut digits = [0u8; 20];
    let mut count = 0;
    loop {
        digits[count] = b'0' + (value % 10) as u8;
        count += 1;
        value /= 10;
        if value == 0 {
            break;
        }
    }
    while count > 0 {
        count -= 1;
        output[*cursor] = digits[count];
        *cursor += 1;
    }
    debug_assert!(*cursor - start <= 20);
}
