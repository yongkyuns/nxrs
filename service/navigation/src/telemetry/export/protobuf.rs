//! Standard Protobuf sensor-batch fields, appended directly to the retained
//! frame. The two bounded generated IMU blocks are reserved once with capture.
#[rustfmt::skip]
#[allow(dead_code, non_snake_case, non_camel_case_types, unused_parens, unused_variables, unused_imports)]
mod generated {
    include!(concat!(env!("OUT_DIR"), "/messages.rs"));
}

use super::{Sample, ACCURACY_BITS, ALTITUDE, CAPTURE_TIME, TEMPERATURE_UNAVAILABLE, VELOCITY};
use crate::telemetry::clock::ClockAnchor;
use generated::nxrs_::telemetry_::v1_ as schema;
use micropb::{size, MessageEncode, PbEncoder, Tag};

// SensorBatch's field numbers are stable protocol IDs. The independent
// Protobuf peer checks these fields against sensor.proto.
fn length(field: u32, message: &impl MessageEncode) -> usize {
    let size = message.compute_size();
    size::sizeof_tag(Tag::from_parts(field, 2)) + size::sizeof_varint32(size as u32) + size
}

fn append(output: &mut [u8], field: u32, message: &impl MessageEncode) -> Option<usize> {
    let tag = Tag::from_parts(field, 2);
    let size = message.compute_size();
    let bytes = size::sizeof_tag(tag) + size::sizeof_varint32(size as u32) + size;
    let mut encoder = PbEncoder::new(output.get_mut(..bytes)?);
    encoder.encode_tag(tag).ok()?;
    encoder.encode_varint32(size as u32).ok()?;
    message.encode(&mut encoder).ok()?;
    Some(bytes)
}

/// Two bounded, reusable schema-generated blocks. GNSS messages are encoded
/// directly into the output alongside the clock, without a retained queue.
#[derive(Default)]
pub(super) struct ImuBlocks {
    lanes: [schema::ImuBlock; 2],
    bytes: [usize; 2],
}

const _: () = assert!(std::mem::size_of::<ImuBlocks>() <= 2048);

impl ImuBlocks {
    pub(super) fn clear(&mut self) {
        for lane in &mut self.lanes {
            lane.first_sequence = None;
            lane.first_time_ms = None;
            lane.float_mask = None;
            lane.sequence_deltas.clear();
            lane.elapsed_ms.clear();
            lane.counts.clear();
            lane.values.clear();
        }
        self.bytes = [0; 2];
    }

    pub(super) fn len(&self) -> usize {
        self.bytes[0] + self.bytes[1]
    }

    /// Reject before releasing the capture credit if the complete block no
    /// longer fits. Only the generated block for this source is resized.
    pub(super) fn add(
        &mut self,
        index: usize,
        sample: Sample,
        previous: Option<(u32, u64)>,
        counts: Option<[u8; 12]>,
        available: usize,
    ) -> bool {
        let lane = &mut self.lanes[index];
        let sequence_len = lane.sequence_deltas.len();
        let elapsed_len = lane.elapsed_ms.len();
        let counts_len = lane.counts.len();
        let values_len = lane.values.len();
        let float_mask = lane.float_mask;
        let first = previous.is_none();
        let ordinal = if let Some((sequence, time)) = previous {
            let delta = sample.sequence.wrapping_sub(sequence);
            if delta != 1 || sequence_len != 0 {
                if sequence_len == 0 {
                    lane.sequence_deltas
                        .extend(std::iter::repeat_n(1, elapsed_len));
                }
                lane.sequence_deltas.push(delta);
            }
            lane.elapsed_ms.push(sample.time.wrapping_sub(time));
            elapsed_len + 1
        } else {
            lane.first_sequence = Some(sample.sequence);
            lane.first_time_ms = Some(sample.time);
            0
        };
        if let Some(counts) = counts {
            for pair in counts.chunks_exact(2) {
                lane.counts
                    .push(i16::from_le_bytes(pair.try_into().unwrap()));
            }
        } else {
            lane.float_mask = Some(float_mask.unwrap_or(0) | (1 << ordinal));
            lane.values.extend(sample.values.map(f32::from_bits));
        }
        let bytes = length(index as u32 + 1, lane);
        if bytes + self.bytes[1 - index] > available {
            lane.sequence_deltas.truncate(sequence_len);
            lane.elapsed_ms.truncate(elapsed_len);
            lane.counts.truncate(counts_len);
            lane.values.truncate(values_len);
            lane.float_mask = float_mask;
            if first {
                lane.first_sequence = None;
                lane.first_time_ms = None;
            }
            return false;
        }
        self.bytes[index] = bytes;
        true
    }

    pub(super) fn finish(&self, output: &mut [u8]) -> usize {
        let mut end = 0;
        for (index, lane) in self.lanes.iter().enumerate() {
            if self.bytes[index] != 0 {
                end +=
                    append(&mut output[end..], index as u32 + 1, lane).expect("admitted IMU block");
            }
        }
        end
    }
}

pub(super) fn clock(output: &mut [u8], anchor: Option<ClockAnchor>) -> usize {
    anchor.map_or(0, |anchor| {
        let message = schema::Clock {
            utc_offset_ms: Some(anchor.offset_ms),
            since_ms: Some(anchor.since_ms),
        };
        append(output, 4, &message).expect("bounded clock field")
    })
}

pub(super) fn overflow(output: &mut [u8], source: u8, sequence: u32) -> usize {
    let message = schema::Overflow {
        source: Some(u32::from(source)),
        sequence: Some(sequence),
    };
    append(output, 5, &message).expect("bounded overflow field")
}

pub(super) fn gnss(output: &mut [u8], sample: Sample, words: [u32; 8]) -> Option<usize> {
    let metadata = sample.values[5];
    let bits = |low, high| u64::from(low) | (u64::from(high) << 32);
    let accuracies = ACCURACY_BITS.map(|flag| metadata & flag != 0);
    let mut message = schema::GnssFix {
        sequence: Some(sample.sequence),
        time_ms: Some(sample.time),
        latitude_deg: Some(f64::from_bits(bits(sample.values[0], sample.values[1]))),
        longitude_deg: Some(f64::from_bits(bits(sample.values[2], sample.values[3]))),
        speed_mps: Some(f32::from_bits(sample.values[4])),
        submillisecond_us: Some(metadata & 0x3ff),
        capture_time: Some(metadata & CAPTURE_TIME != 0),
        altitude_m: (metadata & ALTITUDE != 0).then(|| f64::from_bits(bits(words[0], words[1]))),
        horizontal_accuracy_m: accuracies[0].then(|| f32::from_bits(words[5])),
        vertical_accuracy_m: accuracies[1].then(|| f32::from_bits(words[6])),
        speed_accuracy_mps: accuracies[2].then(|| f32::from_bits(words[7])),
        ..Default::default()
    };
    if metadata & VELOCITY != 0 {
        message
            .velocity_ned_mps
            .extend(words[2..5].iter().copied().map(f32::from_bits));
    }
    append(output, 3, &message)
}

/// Append a temperature without allocating or occupying an IMU block.
pub(super) fn temperature(output: &mut [u8], sample: Sample, imu: u8) -> Option<usize> {
    let message = schema::Temperature {
        imu: Some(u32::from(imu)),
        sequence: Some(sample.sequence),
        timestamp_us: Some(sample.time * 1_000 + u64::from(sample.values[1])),
        celsius: (sample.values[0] != TEMPERATURE_UNAVAILABLE)
            .then(|| f32::from_bits(sample.values[0])),
    };
    append(output, 6, &message)
}

/// Describe the configured source layout before any packed sensor batches.
pub(super) fn capture_info(capture: &super::Capture, output: &mut [u8]) -> std::io::Result<usize> {
    let mut info = schema::CaptureInfo {
        imu: Default::default(),
        gnss_rate_millihertz: Some(capture.rates_millihz[2]),
    };
    for (index, rate) in capture.rates_millihz[..2].iter().copied().enumerate() {
        if rate == 0 {
            continue;
        }
        let scale = capture.shared.scales[index];
        info.imu.push(schema::ImuSource {
            source: Some(index as u32 + 1),
            rate_millihertz: Some(rate),
            accel_scale_bits: scale.map(|values| values[0]),
            gyro_scale_bits: scale.map(|values| values[1]),
            temperature: Some(capture.shared.temperature_sources[index]),
        });
    }
    let count = info.compute_size();
    let bytes = output
        .get_mut(..count)
        .ok_or(std::io::ErrorKind::InvalidInput)?;
    info.encode(&mut PbEncoder::new(bytes))
        .map_err(|_| std::io::ErrorKind::InvalidData)?;
    Ok(count)
}
