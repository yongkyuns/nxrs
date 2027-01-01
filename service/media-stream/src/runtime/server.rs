//! Caller-polled HTTP server with one active client. Extra connections are
//! accepted and immediately closed; no queue or background worker is created.

use super::{append, append_number, AudioMode, Metadata, MjpegSession, OfferResult, SessionError, HEADER_CAPACITY};
use camera::Frame;
use crate::wire::{AudioBlock, AudioStamp, MicrophoneState, AV_PATH, CONTROLLED_AV_PATH};
use std::io::{self, Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};

const REQUEST_CAPACITY: usize = 1024;
const _: () = assert!(REQUEST_CAPACITY <= HEADER_CAPACITY);
const WRITE_BUDGET: usize = 4096;
// An inline empty icon avoids a second browser request competing for the
// deliberately single-client server while the image connection is admitted.
const VIEWER: &[u8] = b"<!doctype html><html><head><link rel=\"icon\" href=\"data:,\"></head><body><img src=\"/stream\"></body></html>";

/// HTTP request, send deadline, freshness and write-budget configuration.
#[derive(Clone, Copy, Debug)]
pub struct Options {
    /// Absolute request deadline from accept; defaults to 2000 milliseconds.
    pub request_timeout_ms: u64,
    /// Whole-response/whole-frame send deadline; defaults to 3000 milliseconds.
    pub send_deadline_ms: u64,
    /// Capture timestamps must share the owner clock. None disables the age cap.
    pub max_frame_age_ms: Option<u64>,
    /// Maximum time without output progress. None disables the idle timeout.
    pub idle_timeout_ms: Option<u64>,
    /// Maximum contiguous transport write per poll, selected before startup.
    pub write_budget: usize,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            request_timeout_ms: 2000,
            // A sub-second deadline can abort before TCP's first retransmit.
            // The pending frame stays bounded while a normal retry is allowed.
            send_deadline_ms: 3000,
            max_frame_age_ms: Some(1000),
            idle_timeout_ms: Some(5000),
            write_budget: WRITE_BUDGET,
        }
    }
}

/// Cumulative server counters and most recent completion and error.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ServerStats {
    /// Admitted clients, including HTTP requests that do not start a stream.
    pub accepted: u64,
    /// Closed admitted clients; busy rejections are counted separately.
    pub disconnected: u64,
    /// Number of extra clients rejected while the single-client server was busy.
    pub rejected_busy: u64,
    /// Number of complete frames accepted by transport writers across connections.
    pub frames_completed: u64,
    /// Latest complete image accepted by the transport writer. Retained across
    /// reconnects; consumers must check freshness. This is not remote decoding.
    pub latest_completed: Option<CompletedFrame>,
    /// HTTP rejections, timeouts, clock violations, and connection failures.
    pub errors: u64,
    /// Most recent failure, retained across reconnects without allocating.
    pub last_failure: Option<Failure>,
}

/// Identity and timing of one frame completely written to transport.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CompletedFrame {
    /// Source frame sequence.
    pub sequence: u64,
    /// Source capture epoch on the owner monotonic clock, in milliseconds.
    pub captured_ms: u64,
    /// Transport completion time on the same monotonic clock, in milliseconds.
    pub completed_ms: u64,
}

/// Reason an admitted HTTP connection or media response failed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Failure {
    /// The owner's monotonic time went backwards.
    Clock,
    /// The HTTP request did not complete before its deadline.
    RequestDeadline,
    /// The HTTP response did not complete before its deadline.
    ResponseDeadline,
    /// The connection exceeded its output-idle limit.
    IdleDeadline,
    /// The incoming HTTP request was invalid.
    InvalidRequest,
    /// The offered video frame was invalid.
    InvalidFrame,
    /// The offered audio block was invalid.
    InvalidAudio,
    /// Unexpected input arrived during the response.
    UnexpectedInput,
    /// Configuring the admitted socket failed.
    Configure(io::ErrorKind),
    /// Reading HTTP request bytes failed.
    Read(io::ErrorKind),
    /// Writing HTTP response bytes failed.
    Write(io::ErrorKind),
    /// The bounded multipart response failed.
    Stream(SessionError),
}

/// Progress during one server or HTTP session poll.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Progress {
    /// Whether a client connection remains active.
    pub active: bool,
    /// Bytes written during this poll.
    pub bytes_written: usize,
    /// Whether a frame was admitted for delivery.
    pub frame_accepted: bool,
    /// Whether an audio block was admitted for delivery.
    pub audio_accepted: bool,
    /// Number of completed frames reported by this poll.
    pub frames_completed: u64,
}

struct Request<W> {
    socket: W,
    length: usize,
    deadline: u64,
    audio: AudioMode,
}

struct Reply<W> {
    socket: W,
    bytes: [u8; 256],
    length: usize,
    position: usize,
    deadline: u64,
}

struct Streaming<W, B> {
    session: MjpegSession<W, B>,
    read_closed: bool,
    last_offered: u64,
    last_capture_ms: u64,
    last_write_ms: u64,
    ready: bool,
    metadata_enabled: bool,
    metadata_revision: u64,
    microphone: Option<MicrophoneControl>,
    last_audio: Option<AudioStamp>,
    last_part_audio: bool,
}

impl<W, B> Streaming<W, B> {
    fn audio_requested(&self) -> bool {
        self.session.audio == AudioMode::Legacy
            || self
                .microphone
                .as_ref()
                .is_some_and(|control| !control.muted && control.change == MicrophoneChange::Idle)
    }
}

#[derive(Clone, Copy, Eq, PartialEq)]
enum MicrophoneChange {
    Idle,
    Apply(MicrophoneState),
    Acknowledge(MicrophoneState),
}

struct MicrophoneControl {
    bytes: [u8; MicrophoneState::BYTES],
    received: usize,
    deadline: Option<u64>,
    last_sequence: u64,
    muted: bool,
    change: MicrophoneChange,
}

impl MicrophoneControl {
    fn new() -> Self {
        Self {
            bytes: [0; MicrophoneState::BYTES],
            received: 0,
            deadline: None,
            last_sequence: 0,
            muted: true,
            change: MicrophoneChange::Idle,
        }
    }

    fn read(&mut self, socket: &mut impl Read, now: u64, timeout: u64) -> Result<(), Failure> {
        if self.change != MicrophoneChange::Idle {
            return Ok(());
        }
        if self.deadline.is_some_and(|deadline| now >= deadline) {
            return Err(Failure::RequestDeadline);
        }
        match socket.read(&mut self.bytes[self.received..]) {
            Ok(0) => return Err(Failure::UnexpectedInput),
            Ok(count) if count <= self.bytes.len() - self.received => {
                self.received += count;
                self.deadline.get_or_insert(now.saturating_add(timeout));
            }
            Ok(_) => return Err(Failure::UnexpectedInput),
            Err(error) if retryable(&error) => return Ok(()),
            Err(error) => return Err(Failure::Read(error.kind())),
        }
        if self.received == self.bytes.len() {
            let requested = MicrophoneState::decode(&self.bytes).ok_or(Failure::UnexpectedInput)?;
            if Some(requested.sequence.get()) != self.last_sequence.checked_add(1) {
                return Err(Failure::UnexpectedInput);
            }
            self.change = MicrophoneChange::Apply(requested);
            self.last_sequence = requested.sequence.get();
            self.received = 0;
            self.deadline = None;
        }
        Ok(())
    }
}

enum Client<W, B> {
    Request(Request<W>),
    Reply(Reply<W>),
    Streaming(Streaming<W, B>),
}
#[derive(Clone, Copy)]
enum ReplyKind {
    Clock,
    Viewer,
    Error(&'static [u8]),
}

/// TCP listener for the explicit plaintext/development path. Each poll accepts
/// at most one client and advances the same bounded HTTP session used by TLS.
pub struct Server<B> {
    listener: TcpListener,
    session: HttpSession<TcpStream, B>,
}
impl<B: AsRef<[u8]> + AsMut<[u8]>> Server<B> {
    /// Create a single-client nonblocking TCP server using caller-supplied frame storage and
    /// options.
    pub fn new(listener: TcpListener, buffer: B, options: Options) -> io::Result<Self> {
        listener.set_nonblocking(true)?;
        Ok(Self {
            listener,
            session: HttpSession::new(buffer, options)?,
        })
    }
    /// Return the TCP listener's bound address.
    pub fn local_addr(&self) -> io::Result<SocketAddr> {
        self.listener.local_addr()
    }
    /// Return retained HTTP server counters and the latest completion/failure.
    pub fn stats(&self) -> ServerStats {
        self.session.stats()
    }
    /// Retire the active connection without closing the listener.
    pub fn disconnect(&mut self) {
        self.session.disconnect();
    }
    /// Advance bounded HTTP progress using the latest optional frame and monotonic
    /// milliseconds.
    pub fn poll(&mut self, now_ms: u64, latest: Option<Frame<'_>>) -> io::Result<Progress> {
        self.poll_with_metadata(now_ms, latest, None)
    }
    /// Advance bounded HTTP progress with the latest frame and its optional metadata.
    pub fn poll_with_metadata(
        &mut self,
        now_ms: u64,
        latest: Option<Frame<'_>>,
        metadata: Option<Metadata<'_>>,
    ) -> io::Result<Progress> {
        // Preserve clock refusal before admitting another socket.
        if self.session.last_now_ms.is_some_and(|last| now_ms < last) {
            return Ok(self.session.poll_with_metadata(now_ms, latest, metadata));
        }
        match self.listener.accept() {
            Ok((socket, _)) => {
                if self.session.client.is_none() {
                    if let Err(error) = socket
                        .set_nonblocking(true)
                        .and_then(|()| socket.set_nodelay(true))
                    {
                        let stats = &mut self.session.stats;
                        stats.accepted = stats.accepted.saturating_add(1);
                        stats.disconnected = stats.disconnected.saturating_add(1);
                        stats.errors = stats.errors.saturating_add(1);
                        stats.last_failure = Some(Failure::Configure(error.kind()));
                        return Ok(self.session.poll_with_metadata(now_ms, latest, metadata));
                    }
                }
                self.session.accept(socket, now_ms);
            }
            Err(error) if retryable(&error) => {}
            Err(error) => return Err(error),
        }
        Ok(self.session.poll_with_metadata(now_ms, latest, metadata))
    }
}

/// Bounded HTTP/MJPEG processing over an admitted `Read + Write` transport.
/// The owner supplies scheduling, nonblocking I/O, authentication and time.
/// Request and frame storage are reused until this session is retired.
pub struct HttpSession<W, B> {
    buffer: Option<B>,
    // The request and outgoing part headers use this allocation in turn.
    header: Option<Box<[u8]>>,
    client: Option<Client<W, B>>,
    options: Options,
    stats: ServerStats,
    last_now_ms: Option<u64>,
}

impl<W: Read + Write, B: AsRef<[u8]> + AsMut<[u8]>> HttpSession<W, B> {
    /// Construct an HTTP session with reusable caller-provided frame storage and validated
    /// options.
    pub fn new(mut buffer: B, options: Options) -> io::Result<Self> {
        if buffer.as_ref().is_empty()
            || buffer.as_ref().len() != buffer.as_mut().len()
            || options.request_timeout_ms == 0
            || options.send_deadline_ms == 0
            || !matches!(options.write_budget, 4096 | 8192)
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "invalid streaming capacity or deadline",
            ));
        }
        let mut header = Vec::new();
        header
            .try_reserve_exact(HEADER_CAPACITY)
            .map_err(|_| io::Error::other("metadata storage unavailable"))?;
        header.resize(HEADER_CAPACITY, 0);
        Ok(Self {
            buffer: Some(buffer),
            header: Some(header.into_boxed_slice()),
            client: None,
            options,
            stats: ServerStats::default(),
            last_now_ms: None,
        })
    }

    /// Return retained HTTP server counters and the latest completion/failure.
    pub fn stats(&self) -> ServerStats {
        self.stats
    }

    /// True only between complete multipart frames, after the response header.
    /// Transport maintenance must finish before selecting another capture.
    pub fn ready_for_frame(&self) -> bool {
        self.next_frame_after().is_some()
    }

    /// True after parsing an authorized A/V request. The owner can start the
    /// microphone before the next poll, which begins the HTTP response.
    pub fn audio_requested(&self) -> bool {
        matches!(self.client.as_ref(), Some(Client::Streaming(stream)) if stream.audio_requested())
    }

    /// A controlled stream starts muted and keeps video running while the
    /// owner stops or opens its microphone.
    pub fn microphone_change(&self) -> Option<MicrophoneState> {
        let Some(Client::Streaming(stream)) = self.client.as_ref() else {
            return None;
        };
        match stream.microphone.as_ref()?.change {
            MicrophoneChange::Apply(state) => Some(state),
            _ => None,
        }
    }

    /// Queue the acknowledgement only after capture has reached this state.
    pub fn confirm_microphone_state(&mut self, state: MicrophoneState) -> bool {
        let Some(Client::Streaming(stream)) = self.client.as_mut() else {
            return false;
        };
        let Some(control) = stream.microphone.as_mut() else {
            return false;
        };
        if control.change != MicrophoneChange::Apply(state) {
            return false;
        }
        control.change = MicrophoneChange::Acknowledge(state);
        true
    }

    /// Sequence a new frame must exceed, when the transport can accept it.
    pub fn next_frame_after(&self) -> Option<u64> {
        match self.client.as_ref() {
            Some(Client::Streaming(stream)) if stream.ready => Some(stream.last_offered),
            _ => None,
        }
    }

    /// Borrow the admitted transport without replacing HTTP/frame storage.
    pub fn transport_mut(&mut self) -> Option<&mut W> {
        match self.client.as_mut()? {
            Client::Request(v) => Some(&mut v.socket),
            Client::Reply(v) => Some(&mut v.socket),
            Client::Streaming(v) => Some(v.session.writer_mut()),
        }
    }

    /// Close the current transport and reuse HTTP/frame storage for another
    /// transport type or lifetime, retaining statistics and the monotonic clock.
    pub fn retire<T: Read + Write>(mut self) -> HttpSession<T, B> {
        self.disconnect();
        HttpSession {
            buffer: self.buffer,
            header: self.header,
            client: None,
            options: self.options,
            stats: self.stats,
            last_now_ms: self.last_now_ms,
        }
    }

    /// Attach an already admitted, nonblocking transport. Busy arrivals are
    /// closed immediately. A backwards clock closes both arrivals and active
    /// clients. TLS callers complete peer authentication first.
    pub fn accept(&mut self, socket: W, now_ms: u64) -> bool {
        self.accept_with_prefix(socket, now_ms, &[])
    }

    /// Preserve up to four bytes inspected by an authenticated protocol router.
    /// This is a partial method prefix, never a complete buffered HTTP request.
    pub fn accept_with_prefix(&mut self, socket: W, now_ms: u64, prefix: &[u8]) -> bool {
        self.accept_transport(socket, now_ms, prefix, AudioMode::Disabled)
    }

    /// Admit microphone requests on a transport whose peer has already been
    /// authenticated and authorized for microphone capture by the caller.
    pub fn accept_with_audio(&mut self, socket: W, now_ms: u64, prefix: &[u8]) -> bool {
        self.accept_transport(socket, now_ms, prefix, AudioMode::Legacy)
    }

    /// Admit only controlled A/V for this authenticated transport. The peer
    /// waits for the response header before sending its first command.
    pub fn accept_with_microphone_control(
        &mut self,
        socket: W,
        now_ms: u64,
        prefix: &[u8],
    ) -> bool {
        self.accept_transport(socket, now_ms, prefix, AudioMode::Controlled)
    }

    fn accept_transport(
        &mut self,
        socket: W,
        now_ms: u64,
        prefix: &[u8],
        audio: AudioMode,
    ) -> bool {
        if prefix.len() > 4 {
            return false;
        }
        if !self.advance_clock(now_ms) {
            return false;
        }
        if self.client.is_some() {
            self.stats.rejected_busy = self.stats.rejected_busy.saturating_add(1);
            return false;
        }
        self.stats.accepted = self.stats.accepted.saturating_add(1);
        self.header
            .as_mut()
            .expect("idle server owns header storage")[..prefix.len()]
            .copy_from_slice(prefix);
        self.client = Some(Client::Request(Request {
            socket,
            length: prefix.len(),
            deadline: now_ms.saturating_add(self.options.request_timeout_ms),
            audio,
        }));
        true
    }

    /// Retire the transport and recover the same owned frame storage.
    pub fn into_buffer(mut self) -> B {
        self.disconnect();
        self.buffer
            .take()
            .expect("idle session owns its frame buffer")
    }

    /// Release an active viewer, for example when the owner observes link loss.
    /// The same frame buffer remains available for reconnect.
    pub fn disconnect(&mut self) {
        if let Some(client) = self.client.take() {
            let _ = self.close(client, false);
        }
    }

    /// `now_ms` must not go backwards. A clock violation closes the client and
    /// increments errors; polling can resume once the previous time is reached.
    /// Sequences must increase; each new viewer starts with sequence zero as its
    /// lower bound. Future captures and captures older than the age cap are skipped.
    pub fn poll(&mut self, now_ms: u64, latest: Option<Frame<'_>>) -> Progress {
        self.poll_with_metadata(now_ms, latest, None)
    }
    /// Advance the admitted HTTP transport with optional media and metadata.
    pub fn poll_with_metadata(
        &mut self,
        now_ms: u64,
        latest: Option<Frame<'_>>,
        metadata: Option<Metadata<'_>>,
    ) -> Progress {
        self.poll_media(now_ms, latest, metadata, None)
    }

    /// Offer one audio block on an admitted A/V connection. Audio completions
    /// never update the successful video-delivery counters.
    pub fn poll_media(
        &mut self,
        now_ms: u64,
        latest: Option<Frame<'_>>,
        metadata: Option<Metadata<'_>>,
        audio: Option<AudioBlock<'_>>,
    ) -> Progress {
        let mut progress = Progress::default();
        if !self.advance_clock(now_ms) {
            return progress;
        }
        if let Some(client) = self.client.take() {
            self.client = self.step(client, now_ms, latest, metadata, audio, &mut progress);
        }
        progress.active = self.client.is_some();
        progress
    }

    fn advance_clock(&mut self, now_ms: u64) -> bool {
        if self.last_now_ms.is_some_and(|last| now_ms < last) {
            if let Some(client) = self.client.take() {
                let _ = self.close(client, false);
            }
            self.stats.errors = self.stats.errors.saturating_add(1);
            self.stats.last_failure = Some(Failure::Clock);
            return false;
        }
        self.last_now_ms = Some(now_ms);
        true
    }

    fn step(
        &mut self,
        client: Client<W, B>,
        now: u64,
        latest: Option<Frame<'_>>,
        metadata: Option<Metadata<'_>>,
        audio: Option<AudioBlock<'_>>,
        progress: &mut Progress,
    ) -> Option<Client<W, B>> {
        match client {
            Client::Request(mut request) => {
                if now >= request.deadline {
                    return self.fail(Client::Request(request), Failure::RequestDeadline);
                }
                let bytes = &mut self.header.as_mut().expect("request owns header storage")
                    [..REQUEST_CAPACITY];
                match request.socket.read(&mut bytes[request.length..]) {
                    Ok(0) => return self.close(Client::Request(request), false),
                    Ok(count) => request.length += count,
                    Err(error) if retryable(&error) => return Some(Client::Request(request)),
                    Err(error) => {
                        return self.fail(Client::Request(request), Failure::Read(error.kind()))
                    }
                }
                let kind = if let Some(end) = bytes[..request.length]
                    .windows(4)
                    .position(|bytes| bytes == b"\r\n\r\n")
                {
                    match request_path(&bytes[..end]) {
                        Some(
                            path @ ("/stream" | "/stream.mjpg" | "/stream?metadata=1" | AV_PATH
                            | CONTROLLED_AV_PATH),
                        ) if (path != AV_PATH || request.audio == AudioMode::Legacy)
                            && (path != CONTROLLED_AV_PATH
                                || request.audio == AudioMode::Controlled) =>
                        {
                            let audio = match path {
                                AV_PATH => AudioMode::Legacy,
                                CONTROLLED_AV_PATH if request.length == end + 4 => {
                                    AudioMode::Controlled
                                }
                                CONTROLLED_AV_PATH => {
                                    return self
                                        .fail(Client::Request(request), Failure::UnexpectedInput)
                                }
                                _ => AudioMode::Disabled,
                            };
                            let metadata_enabled =
                                path == "/stream?metadata=1" || audio != AudioMode::Disabled;
                            let buffer = self
                                .buffer
                                .take()
                                .expect("idle server owns its frame buffer");
                            return Some(Client::Streaming(Streaming {
                                session: MjpegSession::with_header(
                                    request.socket,
                                    buffer,
                                    self.header.take().expect("idle server owns header storage"),
                                    now,
                                    self.options.send_deadline_ms,
                                    audio,
                                ),
                                last_offered: 0,
                                last_capture_ms: 0,
                                read_closed: false,
                                last_write_ms: now,
                                ready: false,
                                metadata_enabled,
                                metadata_revision: 0,
                                microphone: (audio == AudioMode::Controlled)
                                    .then(MicrophoneControl::new),
                                last_audio: None,
                                last_part_audio: false,
                            }));
                        }
                        Some("/clock") => ReplyKind::Clock,
                        Some("/") => ReplyKind::Viewer,
                        Some(_) => ReplyKind::Error(b"404 Not Found"),
                        None => ReplyKind::Error(b"400 Bad Request"),
                    }
                } else if request.length == REQUEST_CAPACITY {
                    ReplyKind::Error(b"431 Request Header Fields Too Large")
                } else {
                    return Some(Client::Request(request));
                };
                if matches!(kind, ReplyKind::Error(_)) {
                    self.stats.errors = self.stats.errors.saturating_add(1);
                    self.stats.last_failure = Some(Failure::InvalidRequest);
                }
                Some(Client::Reply(Reply::new(
                    request.socket,
                    kind,
                    now,
                    self.options.send_deadline_ms,
                )))
            }
            Client::Reply(mut reply) => {
                if now >= reply.deadline {
                    return self.fail(Client::Reply(reply), Failure::ResponseDeadline);
                }
                match reply
                    .socket
                    .write(&reply.bytes[reply.position..reply.length])
                {
                    Ok(0) => {
                        return self.fail(
                            Client::Reply(reply),
                            Failure::Write(io::ErrorKind::WriteZero),
                        )
                    }
                    Ok(count) => {
                        reply.position += count;
                        progress.bytes_written += count;
                    }
                    Err(error) if retryable(&error) => return Some(Client::Reply(reply)),
                    Err(error) => {
                        return self.fail(Client::Reply(reply), Failure::Write(error.kind()))
                    }
                }
                if reply.position == reply.length {
                    self.close(Client::Reply(reply), false)
                } else {
                    Some(Client::Reply(reply))
                }
            }
            Client::Streaming(mut stream) => {
                if self
                    .options
                    .idle_timeout_ms
                    .is_some_and(|idle| now.saturating_sub(stream.last_write_ms) >= idle)
                {
                    return self.fail(Client::Streaming(stream), Failure::IdleDeadline);
                }
                if let Some(control) = stream.microphone.as_mut() {
                    if let Err(error) = control.read(
                        stream.session.writer_mut(),
                        now,
                        self.options.request_timeout_ms,
                    ) {
                        return self.fail(Client::Streaming(stream), error);
                    }
                } else if !stream.read_closed {
                    match stream.session.writer_mut().read(&mut [0; 1]) {
                        // A TCP FIN closes only the request direction. The
                        // viewer may still read; writes/deadlines detect loss
                        // of the other direction without another descriptor.
                        Ok(0) => stream.read_closed = true,
                        Ok(_) => {
                            return self.fail(Client::Streaming(stream), Failure::UnexpectedInput)
                        }
                        Err(error) if retryable(&error) => {}
                        Err(error) => {
                            return self
                                .fail(Client::Streaming(stream), Failure::Read(error.kind()))
                        }
                    }
                }
                let acknowledgement = stream.microphone.as_ref().and_then(|control| match control
                    .change
                {
                    MicrophoneChange::Acknowledge(state) => Some(state),
                    _ => None,
                });
                if let Some(state) = acknowledgement.filter(|_| stream.ready) {
                    let control = stream.microphone.as_mut().expect("controlled stream");
                    if stream.session.offer_microphone_state(state, now) != OfferResult::Accepted {
                        return self.fail(Client::Streaming(stream), Failure::InvalidAudio);
                    }
                    if state.muted != control.muted {
                        stream.last_audio = None;
                    }
                    control.muted = state.muted;
                    control.change = MicrophoneChange::Idle;
                } else if stream.ready {
                    let fresh = |capture_ms| {
                        now.checked_sub(capture_ms).is_some_and(|age| {
                            self.options
                                .max_frame_age_ms
                                .is_none_or(|limit| age <= limit)
                        })
                    };
                    let video = latest.filter(|frame| {
                        frame.sequence > stream.last_offered && fresh(frame.capture.timestamp_ms)
                    });
                    let audio = audio.filter(|block| {
                        stream.audio_requested()
                            && fresh(block.stamp.capture_ms)
                            && stream
                                .last_audio
                                .is_none_or(|previous| block.stamp.follows(previous))
                            && (video.is_none() || !stream.last_part_audio)
                    });
                    if let Some(block) = audio {
                        match stream.session.offer_audio(block, now) {
                            OfferResult::Accepted => {
                                stream.last_audio = Some(block.stamp);
                                stream.last_part_audio = true;
                                progress.audio_accepted = true;
                            }
                            OfferResult::Busy => {}
                            _ => {
                                return self.fail(Client::Streaming(stream), Failure::InvalidAudio)
                            }
                        }
                    } else if let Some(frame) = video {
                        let metadata = metadata.filter(|m| {
                            stream.metadata_enabled && m.revision > stream.metadata_revision
                        });
                        match stream.session.offer_with_metadata(frame, now, metadata) {
                            OfferResult::Accepted => {
                                stream.last_offered = frame.sequence;
                                stream.last_capture_ms = frame.capture.timestamp_ms;
                                progress.frame_accepted = true;
                                stream.last_part_audio = false;
                                if let Some(m) = metadata {
                                    stream.metadata_revision = m.revision;
                                }
                            }
                            OfferResult::Busy => {}
                            _ => {
                                return self.fail(Client::Streaming(stream), Failure::InvalidFrame)
                            }
                        }
                    }
                }
                let before = stream.session.stats();
                let result = if self.options.write_budget == 8192 {
                    stream.session.poll_batch::<8192>(now, self.options.write_budget)
                } else {
                    stream.session.poll(now, self.options.write_budget)
                };
                let after = stream.session.stats();
                let completed = after.completed.saturating_sub(before.completed);
                self.stats.frames_completed = self.stats.frames_completed.saturating_add(completed);
                progress.frames_completed += completed;
                if completed != 0 {
                    self.stats.latest_completed = Some(CompletedFrame {
                        sequence: stream.last_offered,
                        captured_ms: stream.last_capture_ms,
                        completed_ms: now,
                    });
                }
                let bytes = after.bytes_written.saturating_sub(before.bytes_written) as usize;
                progress.bytes_written += bytes;
                if bytes != 0 {
                    stream.last_write_ms = now;
                }
                match result {
                    Ok(result) => stream.ready = result.ready,
                    Err(error) => {
                        return self.fail(Client::Streaming(stream), Failure::Stream(error))
                    }
                }
                Some(Client::Streaming(stream))
            }
        }
    }

    fn fail(&mut self, client: Client<W, B>, reason: Failure) -> Option<Client<W, B>> {
        self.stats.last_failure = Some(reason);
        self.close(client, true)
    }

    fn close(&mut self, client: Client<W, B>, failed: bool) -> Option<Client<W, B>> {
        if let Client::Streaming(stream) = client {
            let (socket, buffer, header, _) = stream.session.into_parts_with_header();
            drop(socket);
            self.buffer = Some(buffer);
            self.header = Some(header);
        }
        self.stats.disconnected = self.stats.disconnected.saturating_add(1);
        self.stats.errors = self.stats.errors.saturating_add(u64::from(failed));
        None
    }
}

impl<W> Reply<W> {
    fn new(socket: W, kind: ReplyKind, now: u64, timeout: u64) -> Self {
        let mut reply = Self {
            socket,
            bytes: [0; 256],
            length: 0,
            position: 0,
            deadline: now.saturating_add(timeout),
        };
        let output = &mut reply.bytes;
        let cursor = &mut reply.length;
        append(output, cursor, b"HTTP/1.1 ");
        append(
            output,
            cursor,
            match kind {
                ReplyKind::Error(status) => status,
                _ => b"200 OK",
            },
        );
        append(output, cursor, b"\r\nConnection: close\r\nContent-Length: ");
        append_number(
            output,
            cursor,
            if matches!(kind, ReplyKind::Viewer) {
                VIEWER.len() as u64
            } else {
                0
            },
        );
        if matches!(kind, ReplyKind::Clock) {
            append(output, cursor, b"\r\nX-Clock-Ms: ");
            append_number(output, cursor, now);
        } else if matches!(kind, ReplyKind::Viewer) {
            append(
                output,
                cursor,
                b"\r\nContent-Type: text/html; charset=utf-8",
            );
        }
        append(output, cursor, b"\r\n\r\n");
        if matches!(kind, ReplyKind::Viewer) {
            append(output, cursor, VIEWER);
        }
        reply
    }
}

fn retryable(error: &io::Error) -> bool {
    matches!(
        error.kind(),
        io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted
    )
}

fn request_path(bytes: &[u8]) -> Option<&str> {
    let text = std::str::from_utf8(bytes).ok()?;
    if text
        .bytes()
        .any(|byte| byte.is_ascii_control() && !matches!(byte, b'\r' | b'\n' | b'\t'))
    {
        return None;
    }
    let mut lines = text.split("\r\n");
    let mut words = lines.next()?.split(' ');
    if words.next()? != "GET" {
        return None;
    }
    let path = words.next()?;
    if !path.starts_with('/')
        || path.bytes().any(|byte| byte <= b' ' || byte >= 127)
        || !matches!(words.next()?, "HTTP/1.0" | "HTTP/1.1")
        || words.next().is_some()
    {
        return None;
    }
    for line in lines {
        let (name, value) = line.split_once(':')?;
        if name.is_empty()
            || !name
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || b"!#$%&'*+-.^_`|~".contains(&byte))
            || value.bytes().any(|byte| byte == b'\r' || byte == b'\n')
            || name.eq_ignore_ascii_case("transfer-encoding")
            || (name.eq_ignore_ascii_case("content-length") && value.trim() != "0")
        {
            return None;
        }
    }
    Some(path)
}
