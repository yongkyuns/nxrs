//! Run the portable watch using its profile-selected capabilities.
#![forbid(unsafe_code)]

use nxrs_smartwatch::{run, Failure};
use std::process::ExitCode;

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            match error {
                Failure::Display(cause) => eprintln!("smartwatch display: {cause:?}"),
                Failure::Touch(cause) => eprintln!("smartwatch touch: {cause:?}"),
                Failure::TouchClosed => eprintln!("smartwatch touch closed"),
            }
            ExitCode::FAILURE
        }
    }
}
