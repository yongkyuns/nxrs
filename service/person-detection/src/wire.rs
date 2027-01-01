//! Bounded JSON and frame identity shared by camera and gateway.
use crate::EVENT_HISTORY;
pub use crate::{Event, EventKind, Presence};
use serde::{
    de::{self, SeqAccess, Visitor},
    ser::SerializeSeq,
    Deserialize, Deserializer, Serialize, Serializer,
};
use std::{fmt, marker::PhantomData};

/// Maximum accepted JSON source metadata length in bytes.
pub const MAX_SOURCE_BYTES: usize = 4096;
/// MIME type identifying versioned detection JSON.
pub const METADATA_TYPE: &str = "application/vnd.nxrs.detection+json";
/// Maximum supported observation age in milliseconds.
pub const MAX_AGE_MS: u64 = 5000;
/// Source-publication freshness timeout in milliseconds.
pub const SOURCE_TIMEOUT_MS: u64 = 1500;
/// Maximum accepted video frame metadata length in bytes.
pub const MAX_VIDEO_BYTES: usize = 4608;
/// UUID identifying Nxrs in-band video metadata in an H.264 SEI message.
pub const VIDEO_SEI_UUID: [u8; 16] = *b"nxrs-video-v1\0\0\0";

/// In-band metadata belongs to the encoded frame carrying it. It does not
/// assume that SSE arrival time equals video playout time.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VideoFrame {
    /// Version of the detection metadata contract.
    pub api_version: Version,
    /// 32-character lowercase hexadecimal video epoch identifier.
    pub epoch: String,
    /// Source frame sequence within its video epoch.
    pub frame_sequence: u64,
    /// Original video frame capture time in source monotonic milliseconds.
    pub frame_capture_ms: u64,
    /// Optional source detection metadata associated with the encoded frame.
    pub source: Option<Source>,
}
impl VideoFrame {
    /// Validate frame identity and any included observation's relation to capture time.
    pub fn validate(&self) -> Result<(), &'static str> {
        if self.epoch.len() != 32
            || !self
                .epoch
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
            || self.frame_sequence == 0
        {
            return Err("invalid video identity");
        }
        if let Some(s) = &self.source {
            s.validate()?;
            if s.emitted_ms > self.frame_capture_ms.saturating_add(1000)
                || s.latest.as_ref().is_some_and(|o| {
                    o.frame_sequence > self.frame_sequence || o.captured_ms > self.frame_capture_ms
                })
            {
                return Err("future video observation");
            }
        }
        Ok(())
    }
    /// Validate and encode frame metadata into bounded JSON bytes.
    pub fn encode(&self) -> Result<Vec<u8>, &'static str> {
        self.validate()?;
        let json = serde_json::to_vec(self).map_err(|_| "invalid video metadata")?;
        if json.len() > MAX_VIDEO_BYTES {
            return Err("video metadata capacity");
        }
        Ok(json)
    }

    /// Decode size-limited JSON metadata and validate its frame identity.
    pub fn decode(json: &[u8]) -> Result<Self, &'static str> {
        if json.len() > MAX_VIDEO_BYTES {
            return Err("video metadata capacity");
        }
        let frame: Self = serde_json::from_slice(json).map_err(|_| "invalid video metadata")?;
        frame.validate()?;
        Ok(frame)
    }

    /// H.264 user_data_unregistered SEI, including Annex-B start code and RBSP
    /// escaping. Insert after the access-unit delimiter, before its VCL slices.
    pub fn sei(&self) -> Result<Vec<u8>, &'static str> {
        let json = self.encode()?;
        let mut rbsp = Vec::with_capacity(json.len() + 40);
        rbsp.push(5);
        let mut length = VIDEO_SEI_UUID.len() + json.len();
        while length >= 255 {
            rbsp.push(255);
            length -= 255;
        }
        rbsp.push(length as u8);
        rbsp.extend(VIDEO_SEI_UUID);
        rbsp.extend(json);
        rbsp.push(128);
        let mut nal = Vec::with_capacity(rbsp.len() + 32);
        nal.extend([0, 0, 0, 1, 6]);
        let mut zeros = 0;
        for b in rbsp {
            if zeros >= 2 && b <= 3 {
                nal.push(3);
                zeros = 0;
            }
            nal.push(b);
            zeros = if b == 0 { zeros + 1 } else { 0 };
        }
        Ok(nal)
    }
}

/// Supported detection metadata API version.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Version {
    /// Version 1.
    #[serde(rename = "1")]
    V1,
}
/// Object class admitted by this metadata format.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Class {
    /// Person object.
    Person,
}
/// Fixed storage, encoded as a JSON list. Reject excess elements during decode.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Bounded<T, const N: usize>(pub [Option<T>; N]);
impl<T, const N: usize> Default for Bounded<T, N> {
    fn default() -> Self {
        Self(std::array::from_fn(|_| None))
    }
}
impl<T, const N: usize> Bounded<T, N> {
    /// Iterate over occupied entries in bounded storage.
    pub fn iter(&self) -> impl Iterator<Item = &T> {
        self.0.iter().flatten()
    }
    /// Append a value into the first available slot or return a capacity error.
    pub fn push(&mut self, value: T) -> Result<(), &'static str> {
        let slot = self
            .0
            .iter_mut()
            .find(|v| v.is_none())
            .ok_or("list capacity")?;
        *slot = Some(value);
        Ok(())
    }
}
impl<T: Serialize, const N: usize> Serialize for Bounded<T, N> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut seq = serializer.serialize_seq(Some(self.iter().count()))?;
        for v in self.iter() {
            seq.serialize_element(v)?;
        }
        seq.end()
    }
}
impl<'de, T: Deserialize<'de>, const N: usize> Deserialize<'de> for Bounded<T, N> {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct List<T, const N: usize>(PhantomData<T>);
        impl<'de, T: Deserialize<'de>, const N: usize> Visitor<'de> for List<T, N> {
            type Value = Bounded<T, N>;
            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                write!(f, "at most {N} elements")
            }
            fn visit_seq<A: SeqAccess<'de>>(self, mut a: A) -> Result<Self::Value, A::Error> {
                let mut out = Bounded::default();
                for slot in &mut out.0 {
                    match a.next_element()? {
                        Some(v) => *slot = Some(v),
                        None => return Ok(out),
                    }
                }
                if a.next_element::<de::IgnoredAny>()?.is_some() {
                    return Err(de::Error::custom("list capacity"));
                }
                Ok(out)
            }
        }
        d.deserialize_seq(List::<T, N>(PhantomData))
    }
}
/// Object rectangle in normalized 0–1000 coordinates of the source image.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Bounds {
    /// Left edge in horizontal permille coordinates.
    pub left: u16,
    /// Top edge in vertical permille coordinates.
    pub top: u16,
    /// Right edge in horizontal permille coordinates.
    pub right: u16,
    /// Bottom edge in vertical permille coordinates.
    pub bottom: u16,
}
/// One classified object with a confidence and source image rectangle.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Object {
    /// Detected object class.
    pub class: Class,
    /// Object confidence in permille, in the range 0 through 1000.
    pub score_permille: u16,
    /// Normalized source image bounding rectangle.
    pub bounds: Bounds,
}
/// Inference observation with source identity, timing and bounded detections.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Observation {
    /// Source frame sequence within its video epoch.
    pub frame_sequence: u64,
    /// Original frame capture epoch in source monotonic milliseconds.
    pub captured_ms: u64,
    /// Measured inference duration in microseconds.
    pub inference_us: u64,
    /// Image-level person confidence in permille.
    pub person_score_permille: u16,
    /// Up to ten localized object detections.
    pub objects: Bounded<Object, 10>,
    /// Additional localized detections were omitted due to capacity.
    pub truncated: bool,
}
/// One source publication of current person state and event history.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Source {
    /// Version of the detection metadata contract.
    pub api_version: Version,
    /// Nonzero monotonically increasing publication identifier in this source lifetime.
    pub publication_id: u64,
    /// Publication emission time on the source monotonic millisecond clock.
    pub emitted_ms: u64,
    /// Current presence state determined by the source.
    pub presence: Presence,
    /// Whether the selected detector supports object localization.
    pub localization: bool,
    /// Most recent usable inference observation, if available.
    pub latest: Option<Observation>,
    /// Total count of source presence events.
    pub event_count: u64,
    /// Bounded recent events in increasing event-ID order.
    pub events: Bounded<Event, EVENT_HISTORY>,
}
impl Source {
    /// Validate publication identity, observation ages, confidence, rectangles and event
    /// ordering.
    pub fn validate(&self) -> Result<(), &'static str> {
        if self.publication_id == 0 {
            return Err("invalid publication");
        }
        if let Some(o) = &self.latest {
            if o.frame_sequence == 0
                || o.captured_ms > self.emitted_ms
                || o.person_score_permille > 1000
                || (!self.localization && (o.objects.iter().next().is_some() || o.truncated))
            {
                return Err("invalid observation");
            }
            for v in o.objects.iter() {
                let b = v.bounds;
                if v.score_permille > 1000
                    || b.left >= b.right
                    || b.top >= b.bottom
                    || b.right > 1000
                    || b.bottom > 1000
                {
                    return Err("invalid box");
                }
            }
        } else if self.presence != Presence::Unavailable {
            return Err("missing observation");
        }
        let mut previous = 0;
        for e in self.events.iter() {
            if e.id <= previous || e.id > self.event_count || e.at_ms > self.emitted_ms {
                return Err("invalid event");
            }
            previous = e.id;
        }
        if self.events.iter().last().map(|e| e.id).unwrap_or(0) != self.event_count {
            return Err("missing events");
        }
        Ok(())
    }
    /// Validate and encode the source publication into caller-provided bounded JSON storage.
    pub fn encode(&self, output: &mut [u8]) -> Result<usize, &'static str> {
        self.validate()?;
        let capacity = output.len();
        let mut tail = output;
        serde_json::to_writer(&mut tail, self).map_err(|_| "metadata capacity")?;
        Ok(capacity - tail.len())
    }
    /// Decode size-limited JSON and validate the source publication.
    pub fn decode(bytes: &[u8]) -> Result<Self, &'static str> {
        if bytes.len() > MAX_SOURCE_BYTES {
            return Err("metadata capacity");
        }
        let v: Self = serde_json::from_slice(bytes).map_err(|_| "invalid metadata")?;
        v.validate()?;
        Ok(v)
    }
}
/// Gateway-accepted metadata associated with a particular stream session and frame.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Update {
    /// Identifier of the active source stream session.
    pub source_session_id: String,
    /// Source frame sequence within its video epoch.
    pub frame_sequence: u64,
    /// Original video frame capture time in source monotonic milliseconds.
    pub frame_capture_ms: u64,
    /// Validated current source publication.
    pub source: Source,
}
/// Gateway's current camera detection status with freshness information.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Snapshot {
    /// Version of the detection metadata contract.
    pub api_version: Version,
    /// Camera identity within the gateway.
    pub camera_id: String,
    /// Source stream session ID when a source is active.
    pub source_session_id: Option<String>,
    /// Gateway revision of the snapshot.
    pub revision: u64,
    /// Whether the camera's metadata source is currently online.
    pub source_online: bool,
    /// Gateway-visible presence state.
    pub presence: Presence,
    /// Elapsed monotonic milliseconds within the source stream session.
    pub stream_elapsed_ms: u64,
    /// Source-owner age advanced by monotonic time since gateway receipt, not sensor/UTC age.
    pub observation_age_ms: Option<u64>,
    /// Remaining validity of the current metadata in milliseconds.
    pub valid_for_ms: u64,
    /// True only after source-to-render timing has been independently qualified.
    pub frame_synchronized: bool,
    /// Latest accepted source publication, when available.
    pub source: Option<Source>,
    /// The retained event history has a gap relative to prior observations.
    pub event_gap: bool,
}
