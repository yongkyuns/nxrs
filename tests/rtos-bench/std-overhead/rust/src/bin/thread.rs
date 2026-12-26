// SPDX-License-Identifier: MIT
use nxrs_std_overhead::{Phase, exit, observe};
use std::hint::black_box;
use std::process::ExitCode;
use std::thread;

fn main() -> ExitCode {
    observe(Phase::Before);
    let Ok(worker) = thread::Builder::new()
        .stack_size(4096)
        .spawn(|| black_box(42))
    else {
        return ExitCode::FAILURE;
    };
    let passed = matches!(worker.join(), Ok(42));
    observe(Phase::After);
    exit(passed)
}
