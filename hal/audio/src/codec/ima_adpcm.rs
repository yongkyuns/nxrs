//! Independent mono IMA ADPCM blocks: 320 PCM16 samples in 164 bytes.
//! The little-endian predictor and initial step index occupy a four-byte
//! header. Samples after the predictor use low-nibble-first codes; the
//! final high nibble is zero padding. Each block resets decoder state.

use crate::SAMPLES_PER_BLOCK;

/// Encoded bytes for one 320-sample ADPCM block, including its header.
pub const BLOCK_BYTES: usize = 4 + (SAMPLES_PER_BLOCK - 1).div_ceil(2);

const STEPS: [i32; 89] = [
    7, 8, 9, 10, 11, 12, 13, 14, 16, 17, 19, 21, 23, 25, 28, 31, 34, 37, 41, 45, 50, 55, 60, 66,
    73, 80, 88, 97, 107, 118, 130, 143, 157, 173, 190, 209, 230, 253, 279, 307, 337, 371, 408, 449,
    494, 544, 598, 658, 724, 796, 876, 963, 1060, 1166, 1282, 1411, 1552, 1707, 1878, 2066, 2272,
    2499, 2749, 3024, 3327, 3660, 4026, 4428, 4871, 5358, 5894, 6484, 7132, 7845, 8630, 9493,
    10442, 11487, 12635, 13899, 15289, 16818, 18500, 20350, 22385, 24623, 27086, 29794, 32767,
];
const INDEX_CHANGE: [i32; 8] = [-1, -1, -1, -1, 2, 4, 6, 8];

/// The encoded block cannot be decoded safely.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum DecodeError {
    /// The step index is out of range or the reserved header byte is nonzero.
    InvalidHeader,
    /// The unused final nibble does not contain the required padding.
    InvalidPadding,
}

struct State {
    predictor: i32,
    index: usize,
}

impl State {
    fn step(&self) -> i32 {
        STEPS[self.index]
    }

    fn advance(&mut self, code: u8) -> i16 {
        let step = self.step();
        let mut delta = step >> 3;
        if code & 4 != 0 {
            delta += step;
        }
        if code & 2 != 0 {
            delta += step >> 1;
        }
        if code & 1 != 0 {
            delta += step >> 2;
        }
        self.update(code, delta)
    }

    fn update(&mut self, code: u8, magnitude: i32) -> i16 {
        let delta = if code & 8 != 0 { -magnitude } else { magnitude };
        self.predictor = (self.predictor + delta).clamp(i32::from(i16::MIN), i32::from(i16::MAX));
        self.index = (self.index as i32 + INDEX_CHANGE[usize::from(code & 7)])
            .clamp(0, (STEPS.len() - 1) as i32) as usize;
        self.predictor as i16
    }

    fn quantize(&mut self, sample: i16) -> u8 {
        let step = self.step();
        let difference = i32::from(sample) - self.predictor;
        let mut code = if difference < 0 { 8 } else { 0 };
        let mut magnitude = difference.abs();
        let mut delta = step >> 3;
        if magnitude >= step {
            code |= 4;
            magnitude -= step;
            delta += step;
        }
        if magnitude >= step >> 1 {
            code |= 2;
            magnitude -= step >> 1;
            delta += step >> 1;
        }
        if magnitude >= step >> 2 {
            code |= 1;
            delta += step >> 2;
        }
        self.update(code, delta);
        code
    }
}

/// Encode one block without allocation. The header seeds the predictor
/// with the first PCM sample and estimates the initial step from its
/// first difference; no decoder history is needed across blocks.
pub fn encode(samples: &[i16; SAMPLES_PER_BLOCK], bytes: &mut [u8; BLOCK_BYTES]) {
    let delta = (i32::from(samples[1]) - i32::from(samples[0])).abs();
    let index = STEPS
        .partition_point(|&step| step < delta)
        .min(STEPS.len() - 1);
    let mut state = State {
        predictor: i32::from(samples[0]),
        index,
    };
    bytes[..2].copy_from_slice(&samples[0].to_le_bytes());
    bytes[2] = index as u8;
    bytes[3] = 0;
    let (pairs, tail) = samples[1..].as_chunks::<2>();
    for (byte, &[low, high]) in bytes[4..].iter_mut().zip(pairs) {
        *byte = state.quantize(low) | (state.quantize(high) << 4);
    }
    bytes[BLOCK_BYTES - 1] = state.quantize(tail[0]);
}

/// Decode exactly one complete block. Invalid header/padding is rejected
/// before modifying caller storage.
pub fn decode(
    bytes: &[u8; BLOCK_BYTES],
    samples: &mut [i16; SAMPLES_PER_BLOCK],
) -> Result<(), DecodeError> {
    let index = usize::from(bytes[2]);
    if index >= STEPS.len() || bytes[3] != 0 {
        return Err(DecodeError::InvalidHeader);
    }
    if bytes[BLOCK_BYTES - 1] & 0xf0 != 0 {
        return Err(DecodeError::InvalidPadding);
    }
    samples[0] = i16::from_le_bytes([bytes[0], bytes[1]]);
    let mut state = State {
        predictor: i32::from(samples[0]),
        index,
    };
    let (pairs, tail) = samples[1..].as_chunks_mut::<2>();
    for ([low, high], &byte) in pairs.iter_mut().zip(&bytes[4..]) {
        *low = state.advance(byte & 0x0f);
        *high = state.advance(byte >> 4);
    }
    tail[0] = state.advance(bytes[BLOCK_BYTES - 1] & 0x0f);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    // FNV-1a makes the entire independent block and decoded PCM fixture
    // checkable without a long literal or additional test dependencies.
    fn hash(bytes: impl IntoIterator<Item = u8>) -> u64 {
        bytes.into_iter().fold(0xcbf29ce484222325, |value, byte| {
            (value ^ u64::from(byte)).wrapping_mul(0x100000001b3)
        })
    }

    #[test]
    fn matches_independent_ima_adpcm_vector() {
        // Synthetic full-range input. The reference was generated with
        // Python 3.9 audioop.lin2adpcm/adpcm2lin using predictor -32768,
        // step index 36, swapped nibble order and one pad nibble removed.
        let source =
            std::array::from_fn(|i| (((i * i * 97 + i * 123) % 65536) as i32 - 32768) as i16);
        let mut bytes = [255; BLOCK_BYTES];
        encode(&source, &mut bytes);
        assert_eq!(BLOCK_BYTES, 164);
        assert_eq!(&bytes[..4], &[0, 128, 36, 0]);
        assert_eq!(hash(bytes), 0xe53ec6fd7bac1499);

        let mut decoded = [0; SAMPLES_PER_BLOCK];
        decode(&bytes, &mut decoded).unwrap();
        assert_eq!(
            hash(decoded.iter().flat_map(|sample| sample.to_le_bytes())),
            0x5cac9363bf5c5636
        );
        assert_eq!(decoded[0], source[0]);
    }

    #[test]
    fn silence_is_exact_and_independent_of_preceding_blocks() {
        let mut bytes = [0xff; BLOCK_BYTES];
        encode(&[i16::MIN; SAMPLES_PER_BLOCK], &mut bytes);
        encode(&[0; SAMPLES_PER_BLOCK], &mut bytes);
        assert_eq!(bytes, [0; BLOCK_BYTES]);
        let mut samples = [i16::MAX; SAMPLES_PER_BLOCK];
        decode(&bytes, &mut samples).unwrap();
        assert_eq!(samples, [0; SAMPLES_PER_BLOCK]);
    }

    #[test]
    fn malformed_header_and_padding_do_not_publish_samples() {
        let mut decoded = [-21; SAMPLES_PER_BLOCK];
        for (offset, value, error) in [
            (2, 89, DecodeError::InvalidHeader),
            (3, 1, DecodeError::InvalidHeader),
            (BLOCK_BYTES - 1, 16, DecodeError::InvalidPadding),
        ] {
            let mut bytes = [0; BLOCK_BYTES];
            bytes[offset] = value;
            assert_eq!(decode(&bytes, &mut decoded), Err(error));
            assert_eq!(decoded, [-21; SAMPLES_PER_BLOCK]);
        }
    }
}
