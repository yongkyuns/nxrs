mod workload;
pub use workload::SAMPLES_PER_BLOCK;

fn main() {
    let digest = workload::digest();
    assert_eq!(digest, workload::EXPECTED);
    println!("50 blocks, 16000 samples, 8200 bytes, digest {digest:016x}");
}

#[test]
fn matches_independent_reference() {
    assert_eq!(workload::digest(), workload::EXPECTED);
}
