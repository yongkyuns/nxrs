// SPDX-License-Identifier: MIT
use nxrs_std_overhead::exit;
use std::hint::black_box;
use std::io::Write;
use std::process::ExitCode;

#[derive(Debug)]
struct Sample {
    dropped: u32,
    ready: bool,
}

fn main() -> ExitCode {
    let sample = black_box(Sample {
        dropped: 42,
        ready: true,
    });
    let mut bytes = [0; 64];
    let written = write!(&mut bytes[..], "{sample:?}").is_ok();
    exit(
        written
            && sample.dropped == 42
            && sample.ready
            && &bytes[..36] == b"Sample { dropped: 42, ready: true }\0",
    )
}
