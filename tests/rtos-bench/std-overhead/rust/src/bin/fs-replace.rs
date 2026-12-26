// SPDX-License-Identifier: MIT
use nxrs_std_overhead::{Phase, exit, observe};
use std::fs::{self, File, OpenOptions};
use std::io::{self, ErrorKind, Read, Write};
use std::process::ExitCode;

const RECORD: &str = "/tmp/std-record";
const STAGING: &str = "/tmp/std-record.part";
const OLD: &[u8; 11] = b"sensor=42!\n";
const NEW: &[u8; 11] = b"sensor=73!\n";

fn publish(path: &str, bytes: &[u8; 11]) -> io::Result<()> {
    let mut staging = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(STAGING)?;
    let written = staging.write_all(bytes).and_then(|()| staging.sync_all());
    drop(staging);
    let result = written.and_then(|()| fs::rename(STAGING, path));
    if result.is_err() {
        let _ = fs::remove_file(STAGING);
    }
    result
}

fn matches_record(expected: &[u8; 11]) -> io::Result<bool> {
    let mut file = File::open(RECORD)?;
    let mut bytes = [0; 11];
    file.read_exact(&mut bytes)?;
    Ok(&bytes == expected && file.read(&mut [0])? == 0)
}

fn check() -> io::Result<bool> {
    // Attempt a rename over a directory, then check rollback and cleanup.
    if publish("/tmp/std-directory", NEW).is_ok()
        || !matches_record(OLD)?
        || !File::open(STAGING).is_err_and(|err| err.kind() == ErrorKind::NotFound)
    {
        return Ok(false);
    }

    observe(Phase::Before);
    for _ in 0..3 {
        publish(RECORD, NEW)?;
        if !matches_record(NEW)? {
            return Ok(false);
        }
        observe(Phase::After);
    }
    Ok(true)
}

fn main() -> ExitCode {
    exit(matches!(check(), Ok(true)))
}
