// SPDX-License-Identifier: MIT
use nxrs_std_overhead::{Phase, exit, observe};
use std::hint::black_box;
use std::process::ExitCode;

fn main() -> ExitCode {
    observe(Phase::Before);
    let value = black_box(42_u32);
    let line = format!("samples={value}");
    observe(Phase::Live);
    let passed = line == "samples=42";
    drop(line);
    observe(Phase::After);
    exit(passed)
}
