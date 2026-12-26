// SPDX-License-Identifier: MIT
use nxrs_std_overhead::exit;
use std::fs::{self, OpenOptions};
use std::io::ErrorKind;
use std::process::ExitCode;

fn main() -> ExitCode {
    let tests = [
        (
            OpenOptions::new().open("/tmp/invalid-options"),
            "must specify at least one of read, write, or append access",
        ),
        (
            OpenOptions::new()
                .create_new(true)
                .open("/tmp/invalid-options"),
            "creating or truncating a file requires write or append access",
        ),
        (
            OpenOptions::new()
                .append(true)
                .truncate(true)
                .open("/tmp/invalid-options"),
            "append and truncate cannot both be enabled",
        ),
        (
            OpenOptions::new()
                .read(true)
                .create_new(true)
                .open("/tmp/invalid-options"),
            "creating or truncating a file requires write or append access",
        ),
    ];
    let matched = tests.into_iter().all(|(result, message)| {
        result.is_err_and(|e| e.kind() == ErrorKind::InvalidInput && e.to_string() == message)
    });
    exit(
        matched
            && fs::metadata("/tmp/invalid-options").is_err_and(|e| e.kind() == ErrorKind::NotFound),
    )
}
