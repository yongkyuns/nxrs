//! Host witness for the real producer, bounded store, and telemetry envelope.
//! The runner builds twice with the computed dictionary identity, then supplies
//! the resulting ELF and JSONL stream to the independent host decoder.
#![forbid(unsafe_code)]

use logging::compact::{self, Batch};
use std::io::{self, Write};

#[derive(defmt::Format)]
enum Link {
    Online { attempts: u8, registered: bool },
}

fn main() -> io::Result<()> {
    compact::initialize();
    #[cfg(not(feature = "wrong-dictionary"))]
    logging::info!("motion tracker logging pilot");
    #[cfg(feature = "wrong-dictionary")]
    logging::info!("different firmware dictionary");
    logging::info!("link online");
    logging::info!(
        "seq={} sat={} rssi={} uptime={}",
        42u32,
        12u8,
        -73i32,
        10_000_000_001u64
    );
    logging::warn!("lat={} hdop={}", 43.6426f64, 0.85f32);
    logging::info!(
        "state={:?}",
        Link::Online {
            attempts: 3,
            registered: true,
        }
    );
    logging::error!("tag={}", "net-ready");
    let error = io::Error::from(io::ErrorKind::WouldBlock);
    logging::warn!("opaque={}", logging::display(&error));

    let mut batch = Batch::new();
    let mut output = io::stdout().lock();
    loop {
        assert!(compact::try_drain(&mut batch));
        assert_eq!(batch.dropped(), 0);
        if batch.records() == 0 {
            return output.flush();
        }
        let frame = telemetry::wire::logs::frame(
            &compact::IDENTITY,
            batch.dropped(),
            batch.lengths(),
            batch.bytes(),
        )?;
        output.write_all(frame.bytes())?;
    }
}
