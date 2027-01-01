//! Run the native radio callback matrix in NuttX with simulated radio events.
unsafe extern "C" {
    fn radio_pool_test() -> i32;
}

fn main() {
    for _ in 0..3 {
        assert_eq!(unsafe { radio_pool_test() }, 0);
    }
    println!("RADIO_POOL_PASS");
}
