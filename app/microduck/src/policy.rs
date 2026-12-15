//! Fixed graph from the pinned `velstand.onnx`; no ONNX engine is linked.
//!
//! The exporter checks the graph and retains every float32 constant, including the
//! learned observation normalizer. Weights are decoded during Rust compilation
//! into aligned, immutable floats. There is no runtime model parsing, copying,
//! allocation, pointer cast, or per-weight byte decoding.

use crate::ControlError;

pub const OBSERVATION_LEN: usize = 61;
pub const ACTION_LEN: usize = 14;
pub const MODEL_FLOATS: usize = 197_896;
pub const MODEL_BYTES: usize = MODEL_FLOATS * size_of::<f32>();
/// Dense multiply-accumulates per inference, excluding normalization and ELU.
pub const MODEL_MACS: usize = 61 * 512 + 512 * 256 + 256 * 128 + 128 * 14;

const MODEL_DATA: &[u8; MODEL_BYTES] = include_bytes!("../model/velstand.f32le");

const fn array<const N: usize>(offset: usize) -> [f32; N] {
    let mut result = [0.0; N];
    let mut index = 0;
    while index < N {
        let byte = (offset + index) * 4;
        result[index] = f32::from_le_bytes([
            MODEL_DATA[byte],
            MODEL_DATA[byte + 1],
            MODEL_DATA[byte + 2],
            MODEL_DATA[byte + 3],
        ]);
        index += 1;
    }
    result
}

const fn rows<const INPUT: usize, const OUTPUT: usize>(offset: usize) -> [[f32; INPUT]; OUTPUT] {
    let mut result = [[0.0; INPUT]; OUTPUT];
    let mut index = 0;
    while index < OUTPUT {
        result[index] = array(offset + index * INPUT);
        index += 1;
    }
    result
}

struct Dense<const INPUT: usize, const OUTPUT: usize> {
    weights: [[f32; INPUT]; OUTPUT],
    bias: [f32; OUTPUT],
}

impl<const INPUT: usize, const OUTPUT: usize> Dense<INPUT, OUTPUT> {
    const fn read(offset: usize) -> Self {
        Self {
            weights: rows(offset),
            bias: array(offset + INPUT * OUTPUT),
        }
    }

    fn run<const ELU: bool>(&self, input: &[f32; INPUT], output: &mut [f32; OUTPUT]) {
        // Matching array dimensions bound the work and let the inner dot product
        // use ordinary safe iterators without indexed bounds checks.
        for ((weights, bias), target) in self.weights.iter().zip(&self.bias).zip(output) {
            let mut value = *bias;
            for (weight, sample) in weights.iter().zip(input) {
                value += weight * sample;
            }
            *target = if ELU && value < 0.0 {
                // ONNX Elu(alpha=1), using the platform's std float32 math path.
                value.exp() - 1.0
            } else {
                value
            };
        }
    }
}

struct Model {
    mean: [f32; OBSERVATION_LEN],
    divisor: [f32; OBSERVATION_LEN],
    first: Dense<61, 512>,
    second: Dense<512, 256>,
    third: Dense<256, 128>,
    output: Dense<128, 14>,
}

const FIRST: usize = 2 * OBSERVATION_LEN;
const SECOND: usize = FIRST + 61 * 512 + 512;
const THIRD: usize = SECOND + 512 * 256 + 256;
const OUTPUT: usize = THIRD + 256 * 128 + 128;
const _: () = assert!(OUTPUT + 128 * 14 + 14 == MODEL_FLOATS);
const _: () = assert!(size_of::<Model>() == MODEL_BYTES);

#[allow(long_running_const_eval)]
static MODEL: Model = Model {
    mean: array(0),
    divisor: array(OBSERVATION_LEN),
    first: Dense::read(FIRST),
    second: Dense::read(SECOND),
    third: Dense::read(THIRD),
    output: Dense::read(OUTPUT),
};

/// Reusable 3 KiB inference workspace. All model weights remain immutable.
pub struct Policy {
    wide: [f32; 512],
    narrow: [f32; 256],
}

impl Policy {
    pub const fn new() -> Self {
        Self {
            wide: [0.0; 512],
            narrow: [0.0; 256],
        }
    }

    pub fn infer(
        &mut self,
        observation: &[f32; OBSERVATION_LEN],
    ) -> Result<[f32; ACTION_LEN], ControlError> {
        if !observation.iter().all(|value| value.is_finite()) {
            return Err(ControlError::NonFiniteInput);
        }
        // First and third layers can reuse storage because their inputs live in
        // the other array. These fixed prefixes are smaller than their arrays.
        let normalized = self
            .narrow
            .first_chunk_mut::<OBSERVATION_LEN>()
            .expect("61 observations fit the 256-value workspace");
        for (((target, value), mean), divisor) in normalized
            .iter_mut()
            .zip(observation)
            .zip(&MODEL.mean)
            .zip(&MODEL.divisor)
        {
            *target = (value - mean) / divisor;
        }
        MODEL.first.run::<true>(normalized, &mut self.wide);
        MODEL.second.run::<true>(&self.wide, &mut self.narrow);
        let third = self
            .wide
            .first_chunk_mut::<128>()
            .expect("128 hidden values fit the 512-value workspace");
        MODEL.third.run::<true>(&self.narrow, third);
        let mut action = [0.0; ACTION_LEN];
        MODEL.output.run::<false>(third, &mut action);
        if !action.iter().all(|value| value.is_finite()) {
            return Err(ControlError::NonFiniteAction);
        }
        Ok(action)
    }
}

impl Default for Policy {
    fn default() -> Self {
        Self::new()
    }
}
