use std::hint::black_box;

extern "C" {
    fn study_syslog(bytes: *const u8, len: usize);
}

#[derive(Debug)]
#[allow(dead_code)]
enum State {
    Online { attempts: u8, registered: bool },
}

pub fn emit() {
    logging::install(log::LevelFilter::Trace, |_, line| unsafe {
        study_syslog(line.as_bytes().as_ptr(), line.as_bytes().len());
    })
    .unwrap();
    let seq = black_box(42u32);
    let sat = black_box(12u8);
    let rssi = black_box(-73i32);
    let uptime = black_box(10_000_000_001u64);
    log::info!(target: "logging-study", "link online");
    log::info!(target: "logging-study", "seq={seq} sat={sat} rssi={rssi} uptime={uptime}");
    #[cfg(feature = "rich")]
    {
        let lat = black_box(43.6426f64);
        let hdop = black_box(0.85f32);
        let state = black_box(State::Online {
            attempts: 3,
            registered: true,
        });
        let tag = black_box("net-ready");
        log::info!(target: "logging-study", "lat={lat} hdop={hdop}");
        log::info!(target: "logging-study", "state={state:?}");
        log::info!(target: "logging-study", "tag={tag}");
    }
}
