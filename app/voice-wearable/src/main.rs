//! Run the portable voice wearable using its profile-selected capabilities.
#![forbid(unsafe_code)]

use std::process::ExitCode;
use voice_wearable::entry::run;

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("voice wearable: {error:?}");
            ExitCode::FAILURE
        }
    }
}
