//! Modeled flash and a peer above its authenticated transport boundary.
use crate::phone::{self, Chunk};
use audio::{
    codec::ima_adpcm::{self, BLOCK_BYTES},
    SAMPLES_PER_BLOCK,
};
use connectivity::ble::transfer::{HistoryDemand, HistoryStatus};
use flash::{Error, Geometry, Partition};
use recording::{Gap, Record, RecordMeta};
use std::{cell::RefCell, collections::VecDeque, num::NonZeroU32, rc::Rc};
use voice_wearable::runtime::{PeerTurn, RuntimePeer};
use voice_wearable::{AssistantPeer, Command, PeerError};

const ERASE: usize = 4096;
const PROGRAM: usize = 32;
#[derive(Clone)]
pub struct Nor(Rc<RefCell<Vec<u8>>>);
impl Nor {
    pub fn new(sectors: usize) -> Self {
        Self(Rc::new(RefCell::new(vec![255; sectors * ERASE])))
    }

    // The browser copies the flash bytes between independent WASM instances.
    // The allocation is fixed for the instance lifetime.
    pub fn bytes(&self) -> *mut u8 {
        self.0.borrow_mut().as_mut_ptr()
    }

    pub fn len(&self) -> usize {
        self.0.borrow().len()
    }
}
impl Partition for Nor {
    fn geometry(&self) -> Geometry {
        Geometry {
            capacity: self.len() as u32,
            program_size: PROGRAM as u32,
            erase_size: ERASE as u32,
        }
    }
    fn read(&mut self, offset: u32, output: &mut [u8]) -> Result<(), Error> {
        output.copy_from_slice(
            self.0
                .borrow()
                .get(offset as usize..offset as usize + output.len())
                .ok_or(Error::Io)?,
        );
        Ok(())
    }
    fn program(&mut self, offset: u32, bytes: &[u8]) -> Result<(), Error> {
        assert!(offset as usize % PROGRAM == 0 && bytes.len() % PROGRAM == 0);
        let mut storage = self.0.borrow_mut();
        let to = storage
            .get_mut(offset as usize..offset as usize + bytes.len())
            .ok_or(Error::Io)?;
        if !to.iter().zip(bytes).all(|(old, new)| old & new == *new) {
            return Err(Error::Io);
        }
        to.copy_from_slice(bytes);
        Ok(())
    }
    fn erase(&mut self, offset: u32, length: u32) -> Result<(), Error> {
        assert!(offset as usize % ERASE == 0 && length as usize % ERASE == 0);
        self.0
            .borrow_mut()
            .get_mut(offset as usize..offset as usize + length as usize)
            .ok_or(Error::Io)?
            .fill(255);
        Ok(())
    }
}

#[derive(Default)]
pub struct Peer {
    pub generation: Option<NonZeroU32>,
    pub live_blocks: u32,
    pub finished: Option<Command>,
    pub history: Option<Result<Chunk, HistoryStatus>>,
    pub waveform: VecDeque<u16>,
    pub activity: &'static str,
    active: Option<Command>,
    pub stalled: bool,
}
impl Peer {
    pub fn connect(&mut self, generation: Option<NonZeroU32>) {
        self.generation = generation;
        self.active = None;
        self.finished = None;
        self.history = None;
        self.activity = if generation.is_some() {
            "Ready"
        } else {
            "Disconnected"
        };
        self.live_blocks = 0;
        self.waveform.clear();
    }
    fn check(&self, command: Command) -> Result<(), PeerError> {
        if self.generation != Some(command.peer) {
            Err(PeerError::Closed)
        } else if self.stalled {
            Err(PeerError::Full)
        } else {
            Ok(())
        }
    }
}
impl AssistantPeer for Peer {
    fn authenticated_generation(&self) -> Option<NonZeroU32> {
        self.generation
    }
    fn begin(&mut self, command: Command, _: u64) -> Result<(), PeerError> {
        self.check(command)?;
        self.live_blocks = 0;
        self.waveform.clear();
        self.finished = None;
        self.active = Some(command);
        self.activity = "Receiving live audio";
        Ok(())
    }
    fn offer(
        &mut self,
        command: Command,
        meta: RecordMeta,
        encoded: &[u8; BLOCK_BYTES],
        deadline: u64,
        now: u64,
    ) -> Result<(), PeerError> {
        self.check(command)?;
        if self.active != Some(command)
            || now >= deadline
            || meta.stream_id != command.clip_id
            || meta.first_sample != u64::from(self.live_blocks) * SAMPLES_PER_BLOCK as u64
            || meta.sample_count != SAMPLES_PER_BLOCK as u32
            || meta.missing_before != Gap::None
            || meta.payload_format != voice_wearable::AUDIO_FORMAT
            || meta.payload_version != voice_wearable::VERSION
        {
            return Err(PeerError::Io);
        }
        let mut pcm = [0; SAMPLES_PER_BLOCK];
        ima_adpcm::decode(encoded, &mut pcm).map_err(|_| PeerError::Io)?;
        if self.waveform.len() == 60 {
            self.waveform.pop_front();
        }
        self.waveform.push_back(
            pcm.iter()
                .map(|sample| sample.unsigned_abs())
                .max()
                .unwrap(),
        );
        self.live_blocks += 1;
        Ok(())
    }
    fn finish(&mut self, command: Command, samples: u64, _: u64) -> Result<(), PeerError> {
        self.check(command)?;
        if self.active != Some(command)
            || samples != u64::from(self.live_blocks) * SAMPLES_PER_BLOCK as u64
        {
            return Err(PeerError::Io);
        }
        self.active = None;
        self.finished = Some(command);
        self.activity = "Audio complete";
        Ok(())
    }
    fn abort(&mut self, command: Command, _: u64) {
        if self.active == Some(command) || self.finished == Some(command) {
            self.active = None;
            self.finished = None;
            self.activity = "Interrupted";
        }
    }
    fn revoke_history(&mut self, _: NonZeroU32, _: u64) {
        self.history = None;
    }
}
impl RuntimePeer for Peer {
    fn service(&mut self, _: u64) -> PeerTurn {
        PeerTurn::default()
    }
    fn next_deadline_us(&self) -> Option<u64> {
        None
    }
    fn offer_history(
        &mut self,
        demand: HistoryDemand,
        reply: Result<(Record, &[u8]), HistoryStatus>,
        _: u64,
    ) -> Result<(), PeerError> {
        if self.generation != Some(demand.peer) {
            return Err(PeerError::Closed);
        }
        if self.stalled {
            return Err(PeerError::Full);
        }
        self.history = Some(reply.and_then(|(record, bytes)| phone::chunk(demand, record, bytes)));
        Ok(())
    }
}
