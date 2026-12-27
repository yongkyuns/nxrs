use crate::devices::{Nor, Peer};
use audio::{OrderedBlock, SAMPLES_PER_BLOCK, codec::ima_adpcm};
use connectivity::ble::transfer::HistoryDemand;
use recording::{Cursor, History, Retention};
use serde_json::{Value, json};
use std::num::NonZeroU32;
use voice_wearable::{
    ClipEnd, Directive, END_BYTES, END_FORMAT, Gesture, Input, MAX_BATCH_BYTES, Reply, SessionId,
    VERSION, Voice,
};

const PCM: &[u8] = include_bytes!("../sample.pcm");
const PERIOD: u64 = 20_000;

pub struct Demo {
    voice: Voice<'static, Nor, Peer>,
    gesture: Gesture,
    generation: u32,
    now: u64,
    active: Option<SessionId>,
    next_block: u64,
    first_sample: u64,
    pressed: bool,
    reply_enabled: bool,
    reply_at: Option<u64>,
    battery_ok: bool,
    playback: Vec<i16>,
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
            pressed: false,
            reply_enabled: true,
            reply_at: None,
            battery_ok: true,
            playback: Vec::new(),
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
        self.reply_at = self.voice.peer_mut().finished.map(|_| self.now + 500_000);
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
                self.next_block
            } else {
                u64::MAX
            };
            let reply_at = self.reply_at.unwrap_or(u64::MAX);
            let deadline = self.voice.next_deadline_us().unwrap_or(u64::MAX);
            let event = gesture_at.min(capture_at).min(reply_at).min(deadline);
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
                self.capture();
            }
            if reply_at == event {
                self.reply_at = None;
                let command = self.voice.peer_mut().finished.take();
                if let Some(command) = command.filter(|_| self.reply_enabled) {
                    self.voice.reply(command, Reply::Timer(300), self.now);
                }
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
        let block = OrderedBlock {
            first_sample: self.first_sample,
            timestamp_us: self.now,
            samples,
        };
        let result = self.voice.block(id, &block, self.now);
        self.first_sample += SAMPLES_PER_BLOCK as u64;
        self.next_block += PERIOD;
        self.directive(result.directive);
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
                let target = self.voice.peer_mut();
                target.generation = peer;
                target.finished = None;
                target.history = None;
                self.playback.clear();
                self.reply_at = None;
                self.voice.tick(self.now);
                self.message = if value == 0 {
                    "Phone disconnected"
                } else {
                    "Modeled phone connected"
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
            6 => {
                if let Some(id) = self.active.take() {
                    let directive = self.voice.capture_timeout(id, self.now);
                    self.active = Some(id);
                    self.directive(directive);
                }
            }
            _ => {}
        }
    }
    fn sync(&mut self) {
        self.playback.clear();
        let Some(peer) = self.voice.peer_mut().generation else {
            self.message = "Connect phone first".into();
            return;
        };
        let Some((first, last, _)) = self.last_clip else {
            self.message = "Record a clip first".into();
            return;
        };
        for id in first..=last {
            let demand = HistoryDemand {
                peer,
                id: id as u32,
                cursor: Cursor {
                    history_id: 99,
                    record_id: id,
                },
                offset: 0,
            };
            if self.voice.serve_history(demand, self.now).is_err() {
                self.message = "History transfer failed".into();
                self.playback.clear();
                return;
            }
            match self.voice.peer_mut().history.take() {
                Some(Ok((record, bytes)))
                    if record.meta.payload_format == voice_wearable::AUDIO_FORMAT =>
                {
                    for encoded in bytes.chunks_exact(ima_adpcm::BLOCK_BYTES) {
                        let mut block = [0; SAMPLES_PER_BLOCK];
                        ima_adpcm::decode(encoded.try_into().unwrap(), &mut block).unwrap();
                        self.playback.extend_from_slice(&block);
                    }
                }
                Some(Ok(_)) => {}
                Some(Err(status)) => {
                    self.message = format!("History: {status:?}");
                    self.playback.clear();
                    return;
                }
                None => {
                    self.message = "No response".into();
                    self.playback.clear();
                    return;
                }
            }
        }
        self.message = "Phone received and decoded the committed clip".into();
    }
    pub fn audio(&self) -> &[i16] {
        &self.playback
    }
    pub fn status(&mut self) -> Value {
        let feedback = self.voice.feedback();
        let progress = self.voice.progress();
        let completion = self.voice.completion().copied();
        let peer = self.voice.peer_mut();
        json!({"feedback":format!("{feedback:?}"),"led":self.active.is_some(),"pressed":self.pressed,"time":self.now/1000,"battery_ok":self.battery_ok,"connected":peer.generation.is_some(),"live_blocks":peer.live_blocks,"accepted":completion.map_or(progress.accepted_samples,|c|c.accepted_samples),"committed":completion.map_or(progress.committed_samples,|c|c.end.committed_samples),"end":completion.map(|c|format!("{:?}",c.end.reason)),"outcome":completion.map(|c|format!("{:?}",c.live)),"playback":self.playback.len(),"retained":self.last_clip.map(|(_, _, samples)| samples).unwrap_or_default(),"message":self.message})
    }
}
