//! Fixed graphs from the pinned policy packages; no ONNX engine is linked.
//!
//! The exporter checks the graph and retains every float32 constant, including the
//! learned observation normalizer. Weights are decoded during Rust compilation
//! into aligned, immutable floats. The USB session can place a copy in separate
//! memory regions at startup. Inference never allocates or decodes weights.

use crate::ControlError;
use os::execution::memory::{self, HeapCopy, Region};

pub const OBSERVATION_LEN: usize = 61;
pub const ACTION_LEN: usize = 14;
pub const MODEL_FLOATS: usize = 197_896;
pub const MODEL_BYTES: usize = MODEL_FLOATS * size_of::<f32>();
/// Dense multiply-accumulates per inference, excluding normalization and ELU.
pub const MODEL_MACS: usize = 61 * 512 + 512 * 256 + 256 * 128 + 128 * 14;

/// A weights file exported from one of the checked-in policy packages.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PolicyModel {
    #[default]
    Velstand,
    OpenMdWalk,
    OpenMdStand,
}

impl PolicyModel {
    /// The immutable weights decoded at compile time for this package.
    const fn weights(self) -> &'static Model {
        match self {
            Self::Velstand => &VELSTAND_MODEL,
            Self::OpenMdWalk => &OPENMD_WALK_MODEL,
            Self::OpenMdStand => &OPENMD_STAND_MODEL,
        }
    }
}

const fn array<const N: usize>(data: &[u8; MODEL_BYTES], offset: usize) -> [f32; N] {
    let mut result = [0.0; N];
    let mut index = 0;
    while index < N {
        let byte = (offset + index) * 4;
        result[index] =
            f32::from_le_bytes([data[byte], data[byte + 1], data[byte + 2], data[byte + 3]]);
        index += 1;
    }
    result
}

const fn rows<const INPUT: usize, const OUTPUT: usize>(
    data: &[u8; MODEL_BYTES],
    offset: usize,
) -> [[f32; INPUT]; OUTPUT] {
    let mut result = [[0.0; INPUT]; OUTPUT];
    let mut index = 0;
    while index < OUTPUT {
        result[index] = array(data, offset + index * INPUT);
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
    const fn read(data: &[u8; MODEL_BYTES], offset: usize) -> Self {
        Self {
            weights: rows(data, offset),
            bias: array(data, offset + INPUT * OUTPUT),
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

// Keep independent accumulators so each multiply-add can run while the
// previous result is still in flight.
fn dot(input: &[f32], weights: &[f32], bias: f32) -> f32 {
    let (samples, sample_tail) = input.as_chunks::<4>();
    let (weights, weight_tail) = weights.as_chunks::<4>();
    let (mut sum0, mut sum1, mut sum2, mut sum3) = (bias, 0.0, 0.0, 0.0);
    for ([x0, x1, x2, x3], [w0, w1, w2, w3]) in samples.iter().zip(weights) {
        sum0 = w0.mul_add(*x0, sum0);
        sum1 = w1.mul_add(*x1, sum1);
        sum2 = w2.mul_add(*x2, sum2);
        sum3 = w3.mul_add(*x3, sum3);
    }
    let mut value = (sum0 + sum1) + (sum2 + sum3);
    for (weight, sample) in weight_tail.iter().zip(sample_tail) {
        value = weight.mul_add(*sample, value);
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
const fn decode(data: &[u8; MODEL_BYTES]) -> Model {
    Model {
        mean: array(data, 0),
        divisor: array(data, OBSERVATION_LEN),
        first: Dense::read(data, FIRST),
        second: Dense::read(data, SECOND),
        third: Dense::read(data, THIRD),
        output: Dense::read(data, OUTPUT),
    }
}

#[allow(long_running_const_eval)]
static VELSTAND_MODEL: Model = decode(include_bytes!("../model/velstand.f32le"));
#[allow(long_running_const_eval)]
static OPENMD_WALK_MODEL: Model = decode(include_bytes!("../model/openmd_walk.f32le"));
#[allow(long_running_const_eval)]
static OPENMD_STAND_MODEL: Model = decode(include_bytes!("../model/openmd_stand.f32le"));

/// Select how many rows of the second layer to copy to internal memory.
/// The first and third layers use internal memory in either configuration.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum WeightCache {
    Rows48,
    #[default]
    Rows4,
}

type SecondRows<const ROWS: usize> = [[f32; 512]; ROWS];

enum CachedSecond {
    Rows48(HeapCopy<SecondRows<48>>),
    Rows4(HeapCopy<SecondRows<4>>),
}

impl CachedSecond {
    fn rows(&self) -> &[[f32; 512]] {
        match self {
            Self::Rows48(rows) => &rows[..],
            Self::Rows4(rows) => &rows[..],
        }
    }
}

fn cache_second<const ROWS: usize>(
    model: &Model,
) -> Result<HeapCopy<SecondRows<ROWS>>, memory::Error> {
    HeapCopy::new(
        model.second.weights.first_chunk::<ROWS>().unwrap(),
        Region::Internal,
    )
}

struct CachedWeights {
    full: HeapCopy<Model>,
    first: HeapCopy<Dense<61, 512>>,
    second: CachedSecond,
    third: HeapCopy<Dense<256, 128>>,
}

impl CachedWeights {
    fn new(model: PolicyModel, cache: WeightCache) -> Result<Self, memory::Error> {
        let weights = model.weights();
        Ok(Self {
            full: HeapCopy::new(weights, Region::External)?,
            first: HeapCopy::new(&weights.first, Region::Internal)?,
            second: match cache {
                WeightCache::Rows48 => CachedSecond::Rows48(cache_second(weights)?),
                WeightCache::Rows4 => CachedSecond::Rows4(cache_second(weights)?),
            },
            third: HeapCopy::new(&weights.third, Region::Internal)?,
        })
    }

    fn internal_bytes(&self) -> usize {
        size_of_val(&*self.first) + size_of_val(self.second.rows()) + size_of_val(&*self.third)
    }

    fn run_second(&self, input: &[f32; 512], output: &mut [f32; 256]) {
        let layer = &self.full.second;
        let rows = self.second.rows();
        let count = rows.len();
        let (head, tail) = output.split_at_mut(count);
        Dense::<512, 256>::run_rows::<true>(rows, &layer.bias[..count], input, head);
        Dense::<512, 256>::run_rows::<true>(
            &layer.weights[count..],
            &layer.bias[count..],
            input,
            tail,
        );
    }
}

/// Reusable 3 KiB inference workspace. All model weights remain immutable.
pub struct Policy {
    model: PolicyModel,
    wide: [f32; 512],
    narrow: [f32; 256],
    cached: Option<CachedWeights>,
}

impl Policy {
    pub const fn new() -> Self {
        Self::for_model(PolicyModel::Velstand)
    }

    /// Reserve inference storage for the selected weights. Preparation and
    /// inference must use the same package.
    pub const fn for_model(model: PolicyModel) -> Self {
        Self {
            model,
            wide: [0.0; 512],
            narrow: [0.0; 256],
            cached: None,
        }
    }

    pub(crate) fn prepare_weights(&mut self, cache: WeightCache) -> Result<usize, memory::Error> {
        if !memory::split_heap_available() {
            return Ok(0);
        }
        let weights = match self.cached.as_mut() {
            Some(weights) => weights,
            None => self.cached.insert(CachedWeights::new(self.model, cache)?),
        };
        Ok(weights.internal_bytes())
    }

    pub(crate) fn has_prepared_weights(&self) -> bool {
        self.cached.is_some()
    }

    pub fn infer(
        &mut self,
        observation: &[f32; OBSERVATION_LEN],
    ) -> Result<[f32; ACTION_LEN], ControlError> {
        if !observation.iter().all(|value| value.is_finite()) {
            return Err(ControlError::NonFiniteInput);
        }
        let model = self
            .cached
            .as_ref()
            .map_or_else(|| self.model.weights(), |cached| &*cached.full);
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
