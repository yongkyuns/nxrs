// SPDX-License-Identifier: MIT
use nxrs_std_overhead::{Phase, exit, observe};
use std::fs::File;
use std::io::{ErrorKind, Read};
use std::process::ExitCode;

fn main() -> ExitCode {
    observe(Phase::Before);
    let Ok(mut file) = File::open("/tmp/std-input") else {
        return ExitCode::FAILURE;
    };
    observe(Phase::Live);
    let mut bytes = [0; 11];
    let read = file.read_exact(&mut bytes).is_ok()
        && bytes == *b"sensor=42!\n"
        && matches!(file.read(&mut [0]), Ok(0));
    drop(file);
    let absent = File::open("/tmp/std-absent").is_err_and(|e| e.kind() == ErrorKind::NotFound);
    observe(Phase::After);
    exit(read && absent)
}
