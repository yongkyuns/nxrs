// SPDX-License-Identifier: MIT
use nxrs_std_overhead::{Phase, exit, observe};
use std::fs;
use std::io::ErrorKind;
use std::process::ExitCode;

fn main() -> ExitCode {
    observe(Phase::Before);
    let Ok(bytes) = fs::read("/tmp/std-input") else {
        return ExitCode::FAILURE;
    };
    observe(Phase::Live);
    let read = bytes == b"sensor=42!\n";
    drop(bytes);
    let absent = fs::read("/tmp/std-absent").is_err_and(|e| e.kind() == ErrorKind::NotFound);
    observe(Phase::After);
    exit(read && absent)
}
