// SPDX-License-Identifier: MIT
use nxrs_std_overhead::exit;
use std::hint::black_box;
use std::io::Write;
use std::process::ExitCode;

fn main() -> ExitCode {
    let mut bytes = [0; 32];
    let value = black_box(42.125_f32);
    let written = write!(&mut bytes[..], "value={value:.3}").is_ok();
    exit(written && &bytes[..13] == b"value=42.125\0")
}
