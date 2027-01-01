//! Versioned microphone parts for the camera's authenticated multipart stream.

/// HTTP request path for the original audio/video protocol.
pub const AV_PATH: &str = "/stream?av=1";
/// HTTP header naming the negotiated audio/video version.
pub const AV_HEADER: &str = "x-nxrs-av";
/// Version value for the original audio/video protocol.
pub const AV_VERSION: &str = "1";
/// HTTP request path for the microphone-controlled audio/video protocol.
pub const CONTROLLED_AV_PATH: &str = "/stream?av=2";
/// Version value for bidirectional microphone control.
pub const CONTROLLED_AV_VERSION: &str = "2";
/// MIME type of the microphone-state control or acknowledgement part.
pub const MICROPHONE_STATE_TYPE: &str = "application/vnd.nxrs.microphone-state.v2";
/// MIME type of an encoded PCM16 block.
pub const AUDIO_TYPE: &str = "application/vnd.nxrs.pcm16.v1";
/// PCM sampling rate in samples per second.
pub const SAMPLE_RATE_HZ: u32 = 16_000;
/// Number of samples in one complete mono PCM block.
pub const BLOCK_SAMPLES: u64 = 320;
/// Number of PCM payload bytes in one block.
pub const BLOCK_BYTES: usize = BLOCK_SAMPLES as usize * 2;

/// One command on the authenticated A/V transport, or the acknowledgement
/// sent in its multipart response after the change takes effect.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct MicrophoneState {
    /// Nonzero control sequence identifying a microphone state change.
    pub sequence: core::num::NonZeroU64,
    /// Requested or acknowledged microphone mute state.
    pub muted: bool,
}

impl MicrophoneState {
    /// Encoded byte length of the microphone state message.
    pub const BYTES: usize = 9;

    /// Encode the sequence as big-endian bytes followed by a one-byte mute flag.
    pub fn encode(self) -> [u8; Self::BYTES] {
        let mut bytes = [0; Self::BYTES];
        bytes[..8].copy_from_slice(&self.sequence.get().to_be_bytes());
        bytes[8] = u8::from(self.muted);
        bytes
    }

    /// Decode a state message, rejecting a zero sequence or invalid mute flag.
    pub fn decode(bytes: &[u8; Self::BYTES]) -> Option<Self> {
        let sequence = core::num::NonZeroU64::new(u64::from_be_bytes(bytes[..8].try_into().ok()?))?;
        let muted = match bytes[8] {
            0 => false,
            1 => true,
            _ => return None,
        };
        Some(Self { sequence, muted })
    }
}

/// Identity and time of a PCM block on the camera capture timeline.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct AudioStamp {
    /// Sample offset on the capture timeline. Gaps indicate lost blocks.
    pub first_sample: u64,
    /// Camera monotonic time in the same domain as the JPEG header.
    pub capture_ms: u64,
}

impl AudioStamp {
    /// Return the exclusive sample end when the first sample is block-aligned and addition
    /// cannot overflow.
    pub fn end_sample(self) -> Option<u64> {
        if self.first_sample.is_multiple_of(BLOCK_SAMPLES) {
            self.first_sample.checked_add(BLOCK_SAMPLES)
        } else {
            None
        }
    }

    /// Whether the block begins at or after the previous block's end with a nondecreasing
    /// capture timestamp.
    pub fn follows(self, previous: Self) -> bool {
        previous
            .end_sample()
            .is_some_and(|end| self.first_sample >= end)
            && self.capture_ms >= previous.capture_ms
    }
}

/// One borrowed complete audio block paired with its capture identity.
#[derive(Clone, Copy)]
pub struct AudioBlock<'a> {
    /// Sample position and monotonic capture time for the PCM payload.
    pub stamp: AudioStamp,
    /// One complete block of signed little-endian mono PCM.
    pub pcm: &'a [u8; BLOCK_BYTES],
}
