// The same production encoder and input run on both RTOSes.
#[allow(dead_code)]
#[path = "../../../../hal/audio/src/codec/ima_adpcm.rs"]
mod ima_adpcm;

pub const SAMPLES_PER_BLOCK: usize = 320;
pub const BLOCKS: usize = 50;
pub const EXPECTED: u64 = 0xc5523ff48f73901d;

#[inline(never)]
pub fn digest() -> u64 {
    let samples =
        core::array::from_fn(|i| (((i * i * 97 + i * 123) % 65536) as i32 - 32768) as i16);
    let mut bytes = [0; ima_adpcm::BLOCK_BYTES];
    let mut hash = 0xcbf29ce484222325u64;
    for _ in 0..BLOCKS {
        ima_adpcm::encode(core::hint::black_box(&samples), &mut bytes);
        for byte in core::hint::black_box(&bytes) {
            hash = (hash ^ u64::from(*byte)).wrapping_mul(0x100000001b3);
        }
    }
    hash
}
