//! Qualification of a preconfigured Dynamixel UART.
#![forbid(unsafe_code)]

#[cfg(all(target_os = "nuttx", feature = "mujoco"))]
mod mujoco;
#[cfg(target_os = "nuttx")]
mod tty;

#[cfg(target_os = "nuttx")]
fn main() -> std::process::ExitCode {
    let args = std::env::args().skip(1);
    #[cfg(feature = "mujoco")]
    let args = {
        let mut args = args.peekable();
        if args.next_if(|argument| argument == "mujoco").is_some() {
            return report(mujoco::run(args, false));
        }
        if args
            .next_if(|argument| argument == "mujoco-feetech")
            .is_some()
        {
            return report(mujoco::run(args, true));
        }
        args
    };
    report(tty::run(args))
}

#[cfg(target_os = "nuttx")]
fn report(result: Result<(), impl std::fmt::Debug>) -> std::process::ExitCode {
    match result {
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
