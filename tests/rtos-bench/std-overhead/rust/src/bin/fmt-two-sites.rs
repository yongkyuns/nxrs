// SPDX-License-Identifier: MIT
use nxrs_std_overhead::exit;
use std::hint::black_box;
use std::io::Write;
use std::process::ExitCode;

fn main() -> ExitCode {
    let mut bytes = [0; 32];
    let value = black_box(42_u32);
    let first =
        write!(&mut bytes[..], "samples={value}").is_ok() && &bytes[..11] == b"samples=42\0";
    let other = black_box(31_u32);
    let second =
        write!(&mut bytes[..], "dropped={other}").is_ok() && &bytes[..11] == b"dropped=31\0";
    exit(first && second)
}
