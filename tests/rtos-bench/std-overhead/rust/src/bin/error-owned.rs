// SPDX-License-Identifier: MIT
use nxrs_std_overhead::{Phase, exit, observe};
use std::hint::black_box;
use std::io::{Error, ErrorKind};
use std::process::ExitCode;

fn main() -> ExitCode {
    observe(Phase::Before);
    let error = black_box(Error::new(ErrorKind::InvalidInput, "invalid record"));
    observe(Phase::Live);
    let passed = error.kind() == ErrorKind::InvalidInput;
    drop(error);
    observe(Phase::After);
    exit(passed)
}
