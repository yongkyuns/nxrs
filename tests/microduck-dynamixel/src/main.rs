//! Read-only qualification of a preconfigured CoreS3 Dynamixel UART.
#![forbid(unsafe_code)]

#[cfg(target_os = "nuttx")]
mod tty;

#[cfg(target_os = "nuttx")]
fn main() -> std::process::ExitCode {
    match tty::run() {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("microduck_dxl: {error:?}");
            std::process::ExitCode::FAILURE
        }
    }
}

#[cfg(not(target_os = "nuttx"))]
fn main() -> std::process::ExitCode {
    eprintln!("microduck_dxl requires the CoreS3 Dynamixel test profile");
    std::process::ExitCode::FAILURE
}
