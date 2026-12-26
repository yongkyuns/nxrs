//! Shared host/target corpus. Only the logger transport differs across builds.
use core::hint::black_box;

#[derive(defmt::Format)]
enum State {
    Online { attempts: u8, registered: bool },
}

pub fn scalar() {
    defmt::info!("link online");
    defmt::info!(
        "seq={=u32} sat={=u8} rssi={=i32} uptime={=u64}",
        black_box(42u32),
        black_box(12u8),
        black_box(-73i32),
        black_box(10_000_000_001u64),
    );
}

pub fn rich() {
    scalar();
    defmt::info!(
        "lat={=f64} hdop={=f32}",
        black_box(43.6426f64),
        black_box(0.85f32),
    );
    defmt::info!(
        "state={=?}",
        black_box(State::Online {
            attempts: 3,
            registered: true
        }),
    );
    defmt::info!("tag={=str}", black_box("net-ready"));
}
