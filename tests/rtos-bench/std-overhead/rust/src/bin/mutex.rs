// SPDX-License-Identifier: MIT
use nxrs_std_overhead::exit;
use std::hint::black_box;
use std::process::ExitCode;
use std::sync::Mutex;

fn main() -> ExitCode {
    let lock = Mutex::new(41);
    let Ok(mut value) = black_box(&lock).lock() else {
        return ExitCode::FAILURE;
    };
    *value += black_box(1);
    drop(value);
    exit(matches!(lock.into_inner(), Ok(42)))
}
