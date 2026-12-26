#![no_std]

#[path = "../../../src/workload.rs"]
mod workload;
pub use workload::SAMPLES_PER_BLOCK;

#[unsafe(no_mangle)]
pub extern "C" fn wearable_codec_check() -> u64 {
    let digest = workload::digest();
    assert_eq!(digest, workload::EXPECTED);
    digest
}

#[panic_handler]
fn panic(_: &core::panic::PanicInfo<'_>) -> ! {
    unsafe extern "C" {
        fn abort() -> !;
    }
    unsafe { abort() }
}
