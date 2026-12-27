use crate::{
    devices::{Nor, Peer},
    phone::Download,
};
use audio::{codec::ima_adpcm, OrderedBlock, SAMPLES_PER_BLOCK};
use connectivity::ble::transfer::HistoryStatus;
use recording::{Cursor, Gap, History, Retention};
use serde_json::{json, Value};
use std::num::NonZeroU32;
use voice_wearable::{
    ClipEnd, Directive, Gesture, Input, Reply, SessionId, Voice, END_BYTES, END_FORMAT,
    MAX_BATCH_BYTES, VERSION,
};

const PCM: &[u8] = include_bytes!("../sample.pcm");
const PERIOD: u64 = 20_000;
const MICROPHONE_TIMEOUT: u64 = 2_000_000;

pub struct Demo {
    voice: Voice<'static, Nor, Peer>,
    gesture: Gesture,
    generation: u32,
    now: u64,
    active: Option<SessionId>,
    next_block: u64,
    first_sample: u64,
    live_input: bool,
    microphone_ready: bool,
    microphone_deadline: u64,
    microphone_input: [i16; SAMPLES_PER_BLOCK],
    pressed: bool,
    reply_enabled: bool,
    reply_at: Option<u64>,
    battery_ok: bool,
    download: Download,
    receiving: Vec<i16>,
    playback: Vec<i16>,
    saved_clip: Option<u64>,
    saved_end: Option<ClipEnd>,
    last_clip: Option<(u64, u64, u64)>,
    message: String,
}

impl Demo {
    pub fn new(flash: Nor) -> Self {
        let mut history = History::open(flash, 99, Retention::Preserve).unwrap();
        let range = history.range().unwrap();
        // A reboot loses the live command and staging buffer. Only a durable
        // terminal record identifies the last finished or retained partial clip.
        let last_clip = (range.first.record_id..range.next.record_id)
            .rev()
            .find_map(|last| {
                let mut bytes = [0; END_BYTES];
                let record = history
                    .read(
                        Cursor {
                            history_id: 99,
                            record_id: last,
                        },
                        &mut bytes,
                    )
                    .ok()?;
                if record.meta.payload_format != END_FORMAT
                    || record.meta.payload_version != VERSION
                    || record.meta.sample_count != 1
                    || record.len != bytes.len()
                    || record.meta.stream_id % 2 != 1
                {
                    return None;
                }
                let end = ClipEnd::decode(&bytes)?;
                let first = record.meta.stream_id / 2;
                (range.first.record_id..=last).contains(&first).then_some((
                    first,
                    last,
                    end.committed_samples,
                ))
            });
        let batch = Box::leak(Box::new([0; MAX_BATCH_BYTES]));
        let scratch = Box::leak(Box::new([0; 32]));
        let mut demo = Self {
            voice: Voice::new(history, Peer::default(), batch, scratch).unwrap(),
            gesture: Gesture::default(),
            generation: 0,
            now: 0,
            active: None,
            next_block: 0,
            first_sample: 0,
            live_input: false,
            microphone_ready: false,
            microphone_deadline: 0,
            microphone_input: [0; SAMPLES_PER_BLOCK],
            pressed: false,
            reply_enabled: true,
            reply_at: None,
            battery_ok: true,
            download: Download::default(),
            receiving: Vec::new(),
            playback: Vec::new(),
            saved_clip: None,
            saved_end: None,
            last_clip,
            message: if last_clip.is_some() {
                "Recovered committed clip".into()
            } else {
                "Ready".into()
            },
        };
        demo.input(Input::PowerAllowed(true));
        demo.button(false);
        demo
    }
    fn busy(&self) -> bool {
        self.voice.power_sensitive()
    }
    fn directive(&mut self, directive: Directive) {
        match directive {
            Directive::Open(id) => {
                self.active = Some(id);
                self.first_sample = 0;
                self.next_block = self.now + PERIOD;
                self.microphone_ready = false;
                self.microphone_deadline = self.now + MICROPHONE_TIMEOUT;
                self.message = "Microphone opened".into();
            }
            Directive::Stop(id) => {
                self.active = None;
                self.voice.capture_joined(id, Ok(()), self.now);
                self.after_join();
            }
            Directive::None => {}
        }
    }
    fn after_join(&mut self) {
        if let Some(done) = self.voice.completion() {
            if let Some(terminal) = done.terminal {
                self.last_clip = Some((
                    done.clip_id / 2,
                    terminal.record_id,
                    done.end.committed_samples,
                ));
            }
        }
        self.reply_at = if self.reply_enabled {
            self.voice.peer_mut().finished.map(|_| self.now + 500_000)
        } else {
            None
        };
        self.message = "Microphone released".into();
    }
    fn input(&mut self, input: Input) {
        match self.voice.input(input, self.now) {
            Ok(directive) => self.directive(directive),
            Err(error) => {
                self.message = format!("{error:?}");
                self.gesture.reject_confirmation();
            }
        }
    }
    pub fn button(&mut self, pressed: bool) {
        self.pressed = pressed;
        let busy = self.busy();
        match self.gesture.observe(
            button::State {
                pressed,
                observed_us: self.now,
            },
            self.now,
            busy,
        ) {
            Ok(Some(input)) => self.input(input),
            Ok(None) => {}
            Err(()) => self.input(Input::InputLost),
        }
    }
    pub fn advance(&mut self, ms: u32) {
        let until = self.now + u64::from(ms.min(60_000)) * 1000;
        loop {
            let gesture_at = self.gesture.deadline().unwrap_or(u64::MAX);
            let capture_at = if self.active.is_some() {
                if self.live_input {
                    self.microphone_deadline
                } else {
                    self.next_block
                }
            } else {
                u64::MAX
            };
            let reply_at = self.reply_at.unwrap_or(u64::MAX);
            let deadline = self.voice.next_deadline_us().unwrap_or(u64::MAX);
            let download_at = self.download.deadline().unwrap_or(u64::MAX);
            let event = gesture_at
                .min(capture_at)
                .min(reply_at)
                .min(deadline)
                .min(download_at);
            if event > until {
                break;
            }
            self.now = event;
            self.voice.tick(self.now);
            if gesture_at == event {
                if let Some(input) = self.gesture.confirm(self.now, self.busy()) {
                    self.input(input);
                }
            }
            if capture_at == event {
                if self.live_input {
                    self.microphone_fault(self.active.map_or(0, SessionId::get));
                } else {
                    self.capture();
                }
            }
            if reply_at == event {
                self.reply_at = None;
                if let Some(command) = self
                    .voice
                    .peer_mut()
                    .finished
                    .filter(|_| self.reply_enabled)
                {
                    let accepted = self.voice.reply(command, Reply::Timer(300), self.now);
                    let peer = self.voice.peer_mut();
                    peer.finished = None;
                    peer.activity = if accepted {
                        "Timer set · 5 min"
                    } else {
                        "Reply refused"
                    };
                }
            }
            if download_at == event {
                self.receive_history();
            }
        }
        self.now = until;
        self.voice.tick(self.now);
    }
    fn capture(&mut self) {
        let Some(id) = self.active else {
            return;
        };
        let mut samples = [0; SAMPLES_PER_BLOCK];
        // A short synthesized spoken command, then silence, at the actual microphone sample rate.
        for (index, sample) in samples.iter_mut().enumerate() {
            let offset = (self.first_sample as usize + index) * 2;
            if let Some(bytes) = PCM.get(offset..offset + 2) {
                *sample = i16::from_le_bytes(bytes.try_into().unwrap());
            }
        }
        self.admit(id, self.first_sample, self.next_block, samples);
    }

    fn admit(
        &mut self,
        id: SessionId,
        first_sample: u64,
        timestamp_us: u64,
        samples: [i16; SAMPLES_PER_BLOCK],
    ) {
        let block = OrderedBlock {
            first_sample,
            timestamp_us,
            samples,
        };
        let result = self.voice.block(id, &block, self.now);
        if result.admitted {
            self.first_sample += SAMPLES_PER_BLOCK as u64;
        }
        self.next_block += PERIOD;
        self.directive(result.directive);
    }

    pub fn microphone_ptr(&mut self) -> *mut i16 {
        self.microphone_input.as_mut_ptr()
    }

    pub fn microphone_started(&mut self, session: u64) -> bool {
        if !self.live_input
            || self.microphone_ready
            || self.active.is_none_or(|id| id.get() != session)
        {
            return false;
        }
        self.microphone_ready = true;
        self.next_block = self.now + PERIOD;
        self.microphone_deadline = self.now + MICROPHONE_TIMEOUT;
        true
    }

    // Browser blocks arrive as events. Anchor their sample clock at the
    // microphone start and preserve 20 ms spacing across delivery jitter.
    pub fn microphone_block(&mut self, session: u64, first_sample: u64) -> bool {
        let Some(id) = self
            .active
            .filter(|id| self.live_input && self.microphone_ready && id.get() == session)
        else {
            return false;
        };
        self.microphone_deadline = self.now + MICROPHONE_TIMEOUT;
        self.admit(id, first_sample, self.next_block, self.microphone_input);
        self.active == Some(id)
    }

    pub fn microphone_fault(&mut self, session: u64) {
        if let Some(id) = self.active.filter(|id| id.get() == session) {
            let directive = self.voice.capture_timeout(id, self.now);
            self.directive(directive);
        }
    }

    pub fn control(&mut self, command: u32, value: u32) {
        match command {
            0 => {
                let peer = if value == 0 {
                    None
                } else {
                    self.generation += 1;
                    NonZeroU32::new(self.generation)
                };
                self.voice.peer_mut().connect(peer);
                self.download.interrupt();
                self.reply_at = None;
                self.voice.tick(self.now);
                self.message = if value == 0 {
                    "Phone disconnected"
                } else {
                    "Phone paired"
                }
                .into();
            }
            1 => {
                self.battery_ok = value != 0;
                self.input(Input::PowerAllowed(self.battery_ok));
            }
            2 => self.reply_enabled = value != 0,
            3 => self.voice.peer_mut().stalled = value != 0,
            4 => self.input(Input::Cancel),
            5 => self.sync(),
            6 => self.microphone_fault(self.active.map_or(0, SessionId::get)),
            7 if self.active.is_none() => self.live_input = value != 0,
            _ => {}
        }
    }
    fn sync(&mut self) {
        let Some(peer) = self.voice.peer_mut().generation else {
            self.message = "Connect phone first".into();
            return;
        };
        let Some((first, last, _)) = self.last_clip else {
            self.message = "Record a clip first".into();
            return;
        };
        if self.download.start(peer, 99, first, last + 1, self.now) {
            self.receiving.clear();
        }
        self.message = "Phone requested recording".into();
    }

    fn receive_history(&mut self) {
        let Some(demand) = self.download.request() else {
            return;
        };
        let result = self.voice.serve_history(demand, self.now);
        let response = self.voice.peer_mut().history.take();
        let Some(response) = response.filter(|_| result.is_ok()) else {
            self.download.fail(HistoryStatus::Unavailable);
            self.message = "History transfer failed".into();
            return;
        };
        if let Some((record, bytes)) = self.download.accept(response, self.now) {
            let clip = self.download.first_record_id() * 2;
            if record.meta.payload_format == voice_wearable::AUDIO_FORMAT {
                if record.meta.stream_id != clip
                    || self.download.complete()
                    || record.meta.payload_version != VERSION
                    || record.meta.missing_before != Gap::None
                    || record.meta.first_sample != self.receiving.len() as u64
                    || bytes.len() % ima_adpcm::BLOCK_BYTES != 0
                    || u64::from(record.meta.sample_count)
                        != (bytes.len() / ima_adpcm::BLOCK_BYTES * SAMPLES_PER_BLOCK) as u64
                {
                    self.download.fail(HistoryStatus::Corrupt);
                    return;
                }
                for encoded in bytes.chunks_exact(ima_adpcm::BLOCK_BYTES) {
                    let mut block = [0; SAMPLES_PER_BLOCK];
                    if ima_adpcm::decode(encoded.try_into().unwrap(), &mut block).is_err() {
                        self.download.fail(HistoryStatus::Corrupt);
                        return;
                    }
                    self.receiving.extend_from_slice(&block);
                }
            } else if record.meta.payload_format == END_FORMAT
                && self.download.complete()
                && record.meta.stream_id == clip + 1
                && record.meta.first_sample == 0
                && record.meta.sample_count == 1
                && record.meta.missing_before == Gap::None
                && record.meta.payload_version == VERSION
            {
                if let Some(end) = bytes
                    .as_slice()
                    .try_into()
                    .ok()
                    .and_then(ClipEnd::decode)
                    .filter(|end| end.committed_samples == self.receiving.len() as u64)
                {
                    self.playback = std::mem::take(&mut self.receiving);
                    self.saved_clip = Some(record.meta.stream_id / 2);
                    self.saved_end = Some(end);
                    self.message = "Phone received and decoded the committed clip".into();
                } else {
                    self.download.fail(HistoryStatus::Corrupt);
                }
            } else {
                self.download.fail(HistoryStatus::Corrupt);
            }
        }
        if !self.download.complete() && self.download.deadline().is_none() {
            self.message = self.download.message();
        }
    }
    pub fn audio(&self) -> &[i16] {
        &self.playback
    }
    pub fn status(&mut self) -> Value {
        let feedback = self.voice.feedback();
        let progress = self.voice.progress();
        let completion = self.voice.completion().copied();
        let peer = self.voice.peer_mut();
        json!({
            "feedback": format!("{feedback:?}"),
            "led": self.active.is_some(),
            "capture_session": self.active.map(SessionId::get),
            "live_input": self.live_input,
            "pressed": self.pressed,
            "time": self.now / 1000,
            "battery_ok": self.battery_ok,
            "connected": peer.generation.is_some(),
            "live_blocks": peer.live_blocks,
            "phone_activity": if peer.activity.is_empty() { "Disconnected" } else { peer.activity },
            "waveform": peer.waveform,
            "received_samples": u64::from(peer.live_blocks) * SAMPLES_PER_BLOCK as u64,
            "download": self.download.view(),
            "archive_id": self.saved_clip,
            "archive_end": self.saved_end.map(|end| format!("{:?}", end.reason)),
            "accepted": completion.map_or(progress.accepted_samples, |c| c.accepted_samples),
            "committed": completion.map_or(progress.committed_samples, |c| c.end.committed_samples),
            "end": completion.map(|c| format!("{:?}", c.end.reason)),
            "outcome": completion.map(|c| format!("{:?}", c.live)),
            "playback": self.playback.len(),
            "retained": self.last_clip.map(|(_, _, samples)| samples).unwrap_or_default(),
            "message": self.message,
        })
    }
}
