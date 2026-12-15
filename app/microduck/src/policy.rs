//! Fixed graph from the pinned `velstand.onnx`; no ONNX engine is linked.
//!
//! The exporter checks the graph and retains every float32 constant, including the
//! learned observation normalizer. Weights are decoded during Rust compilation
//! into aligned, immutable floats. The USB session can place a copy in separate
//! memory regions at startup. Inference never allocates or decodes weights.

use crate::ControlError;
use execution::memory::{self, HeapCopy, Region};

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

#[derive(Clone, Copy)]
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
        Self::run_rows::<ELU>(&self.weights, &self.bias, input, output);
    }

    fn run_rows<const ELU: bool>(
        rows: &[[f32; INPUT]],
        biases: &[f32],
        input: &[f32; INPUT],
        output: &mut [f32],
    ) {
        for ((weights, bias), target) in rows.iter().zip(biases).zip(output) {
            let value = dot(input, weights, *bias);
            *target = if ELU && value < 0.0 {
                // ONNX Elu(alpha=1), using the platform's std float32 math path.
                value.exp() - 1.0
            } else {
                value
            };
        }
    }
}

// Reduce loop overhead while preserving the order of float32 accumulation.
fn dot(input: &[f32], weights: &[f32], mut value: f32) -> f32 {
    let (samples, sample_tail) = input.as_chunks::<4>();
    let (weights, weight_tail) = weights.as_chunks::<4>();
    for ([x0, x1, x2, x3], [w0, w1, w2, w3]) in samples.iter().zip(weights) {
        value += w0 * x0;
        value += w1 * x1;
        value += w2 * x2;
        value += w3 * x3;
    }
    for (weight, sample) in weight_tail.iter().zip(sample_tail) {
        value += weight * sample;
    }
    value
}

#[derive(Clone, Copy)]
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

const CACHED_SECOND_ROWS: usize = 48;
type SecondHead = [[f32; 512]; CACHED_SECOND_ROWS];

struct CachedWeights {
    full: HeapCopy<Model>,
    first: HeapCopy<Dense<61, 512>>,
    second: HeapCopy<SecondHead>,
    third: HeapCopy<Dense<256, 128>>,
}

impl CachedWeights {
    const INTERNAL_BYTES: usize =
        size_of::<Dense<61, 512>>() + size_of::<SecondHead>() + size_of::<Dense<256, 128>>();

    fn new() -> Result<Self, memory::Error> {
        Ok(Self {
            full: HeapCopy::new(&MODEL, Region::External)?,
            first: HeapCopy::new(&MODEL.first, Region::Internal)?,
            second: HeapCopy::new(
                MODEL
                    .second
                    .weights
                    .first_chunk::<CACHED_SECOND_ROWS>()
                    .unwrap(),
                Region::Internal,
            )?,
            third: HeapCopy::new(&MODEL.third, Region::Internal)?,
        })
    }

    fn run_second(&self, input: &[f32; 512], output: &mut [f32; 256]) {
        let layer = &self.full.second;
        let (head, tail) = output.split_at_mut(CACHED_SECOND_ROWS);
        Dense::<512, 256>::run_rows::<true>(
            &self.second[..],
            &layer.bias[..CACHED_SECOND_ROWS],
            input,
            head,
        );
        Dense::<512, 256>::run_rows::<true>(
            &layer.weights[CACHED_SECOND_ROWS..],
            &layer.bias[CACHED_SECOND_ROWS..],
            input,
            tail,
        );
    }
}

/// Reusable 3 KiB inference workspace. All model weights remain immutable.
pub struct Policy {
    wide: [f32; 512],
    narrow: [f32; 256],
    cached: Option<CachedWeights>,
}

impl Policy {
    pub const fn new() -> Self {
        Self {
            wide: [0.0; 512],
            narrow: [0.0; 256],
            cached: None,
        }
    }

    pub(crate) fn prepare_weights(&mut self) -> Result<usize, memory::Error> {
        if !memory::split_heap_available() {
            return Ok(0);
        }
        if self.cached.is_none() {
            self.cached = Some(CachedWeights::new()?);
        }
        Ok(CachedWeights::INTERNAL_BYTES)
    }

    pub fn infer(
        &mut self,
        observation: &[f32; OBSERVATION_LEN],
    ) -> Result<[f32; ACTION_LEN], ControlError> {
        if !observation.iter().all(|value| value.is_finite()) {
            return Err(ControlError::NonFiniteInput);
        }
        let model = self.cached.as_ref().map_or(&MODEL, |cached| &*cached.full);
        // First and third layers can reuse storage because their inputs live in
        // the other array. These fixed prefixes are smaller than their arrays.
        let normalized = self
            .narrow
            .first_chunk_mut::<OBSERVATION_LEN>()
            .expect("61 observations fit the 256-value workspace");
        for (((target, value), mean), divisor) in normalized
            .iter_mut()
            .zip(observation)
            .zip(&model.mean)
            .zip(&model.divisor)
        {
            *target = (value - mean) / divisor;
        }
        let first = self
            .cached
            .as_ref()
            .map_or(&model.first, |cached| &*cached.first);
        first.run::<true>(normalized, &mut self.wide);
        if let Some(cached) = &self.cached {
            cached.run_second(&self.wide, &mut self.narrow);
        } else {
            model.second.run::<true>(&self.wide, &mut self.narrow);
        }
        let third = self
            .wide
            .first_chunk_mut::<128>()
            .expect("128 hidden values fit the 512-value workspace");
        let third_weights = self
            .cached
            .as_ref()
            .map_or(&model.third, |cached| &*cached.third);
        third_weights.run::<true>(&self.narrow, third);
        let mut action = [0.0; ACTION_LEN];
        model.output.run::<false>(third, &mut action);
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
