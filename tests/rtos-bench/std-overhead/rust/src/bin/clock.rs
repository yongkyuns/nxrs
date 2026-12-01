// SPDX-License-Identifier: MIT
use nxrs_std_overhead::exit;
use std::process::ExitCode;
use std::time::{Instant, SystemTime, UNIX_EPOCH};

fn main() -> ExitCode {
    let start = Instant::now();
    let realtime = SystemTime::now().duration_since(UNIX_EPOCH);
    let end = Instant::now();
    exit(realtime.is_ok() && end.checked_duration_since(start).is_some())
}
