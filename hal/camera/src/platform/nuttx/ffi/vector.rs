//! Fixed-point DCT and quantization using the ESP32-S3 vector unit.
use jpeg_encoder::{DefaultOperations, Operations, QuantizationTable};

use crate::software_jpeg::CameraOperations;

unsafe extern "C" {
    fn camera_dct_vector(block: *mut i16, scratch: *mut i16, matrix: *const i16);
    fn camera_quantize_vector(
        input: *const i16,
        output: *mut i16,
        reciprocal: *const i16,
        correction: *const i16,
    );
}

#[repr(align(16))]
struct AlignedBlock([i16; 64]);

// Q13 samples of the orthonormal DCT basis, multiplied by sqrt(8) in
// each dimension to preserve the encoder's eightfold coefficient scale.
// The first pass retains two fractional bits; the second rounds once.
static MATRIX: AlignedBlock = AlignedBlock([
    8192, 8192, 8192, 8192, 8192, 8192, 8192, 8192,
    11363, 9633, 6436, 2260, -2260, -6436, -9633, -11363,
    10703, 4433, -4433, -10703, -10703, -4433, 4433, 10703,
    9633, -2260, -11363, -6436, 6436, 11363, 2260, -9633,
    8192, -8192, -8192, 8192, 8192, -8192, -8192, 8192,
    6436, -11363, 2260, 9633, -9633, -2260, 11363, -6436,
    4433, -10703, 10703, -4433, -4433, 10703, -10703, 4433,
    2260, -6436, 9633, -11363, 11363, -9633, 6436, -2260,
]);

pub(crate) struct VectorOperations;

impl Operations for VectorOperations {
    #[inline(always)]
    fn fdct(block: &mut [i16; 64]) {
        if !block.as_ptr().addr().is_multiple_of(16) {
            DefaultOperations::fdct(block);
            return;
        }
        let mut scratch = AlignedBlock([0; 64]);
        // SAFETY: all three arrays are 16-byte aligned and contain 64
        // elements. The first pass writes scratch; the second writes block.
        unsafe {
            camera_dct_vector(block.as_mut_ptr(), scratch.0.as_mut_ptr(), MATRIX.0.as_ptr());
        }
    }

    #[inline(always)]
    fn quantize_block(
        block: &mut [i16; 64],
        output: &mut [i16; 64],
        table: &QuantizationTable,
    ) {
        // The codec aligns the coefficients. A caller-supplied unaligned
        // block still uses the same portable quantizer.
        if !block.as_ptr().addr().is_multiple_of(16) {
            DefaultOperations::quantize_block(block, output, table);
            return;
        }
        table.quantize_with(block, output, |block, reciprocal, correction| {
            let pointer = block.as_mut_ptr();
            // SAFETY: all arrays contain 64 i16 elements and have 16-byte
            // alignment. The native kernel loads each vector before updating
            // it, so exactly coincident input and output are supported.
            unsafe {
                camera_quantize_vector(
                    pointer,
                    pointer,
                    reciprocal.as_ptr(),
                    correction.as_ptr(),
                );
            }
        });
    }
}

impl CameraOperations for VectorOperations {
    fn run<T>(operation: impl FnOnce() -> T) -> T {
        os::execution::with_vector_context(operation)
    }
}
