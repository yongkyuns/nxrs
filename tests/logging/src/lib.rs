#![deny(unsafe_code)]

/// Instantiate the production services that emit diagnostics through the log facade.
pub fn configure(with_gnss: bool) {
    let _ = imu_service::ImuService::new();
    if with_gnss {
        let _ = gnss_service::GnssService::new();
    }
}

#[cfg(all(target_arch = "wasm32", target_os = "unknown"))]
mod browser;
