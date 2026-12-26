#![deny(unsafe_code)]

/// Emit known records through the production log facade.
pub fn configure(with_gnss: bool) {
    log::info!(target: "logging-test", "IMU diagnostic sample");
    if with_gnss {
        log::info!(target: "logging-test", "GNSS diagnostic sample");
    }
}

#[cfg(all(target_arch = "wasm32", target_os = "unknown"))]
mod browser;
