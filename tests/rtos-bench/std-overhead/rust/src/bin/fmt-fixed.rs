// SPDX-License-Identifier: MIT
use nxrs_std_overhead::{Phase, exit, observe};
use std::hint::black_box;
use std::io::Write;
use std::process::ExitCode;

fn main() -> ExitCode {
    observe(Phase::Before);
    let mut bytes = [0; 32];
    let value = black_box(42_u32);
    let written = write!(&mut bytes[..], "samples={value}").is_ok();
    observe(Phase::Live);
    let passed = written && &bytes[..11] == b"samples=42\0";
    observe(Phase::After);
    exit(passed)
}
