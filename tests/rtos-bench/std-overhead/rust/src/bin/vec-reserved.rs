// SPDX-License-Identifier: MIT
use nxrs_std_overhead::{Phase, exit, observe};
use std::hint::black_box;
use std::process::ExitCode;

fn main() -> ExitCode {
    let count = if std::env::args_os().nth(1).is_some() {
        4
    } else {
        1
    };
    for _ in 0..3 {
        observe(Phase::Before);
        let mut buffers: [Option<Vec<u8>>; 4] = Default::default();
        for slot in &mut buffers[..count] {
            let mut bytes = Vec::with_capacity(128);
            bytes.resize(128, black_box(42));
            *slot = Some(bytes);
        }
        observe(Phase::Live);
        let passed = buffers[..count]
            .iter()
            .all(|slot| black_box(slot.as_deref()) == Some(&[42; 128]));
        drop(buffers);
        observe(Phase::After);
        if !passed {
            return ExitCode::FAILURE;
        }
    }
    exit(true)
}
