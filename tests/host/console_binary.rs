//! Real console provider and ABI adapter exercised through a host PTY.
//! The Python harness substitutes only NuttX's write-room ioctl and injected
//! interruptions; terminal configuration, poll, read and write remain native.
#![allow(dead_code)]

use std::io::{self, Read, Write};
use std::time::{Duration, Instant};

#[path = "../../hal/console/src/ownership.rs"]
mod ownership;
#[path = "../../hal/console/src/platform/nuttx/mod.rs"]
mod provider;
#[path = "../../hal/console/src/platform/unbound.rs"]
mod unbound;

fn ready() {
    println!("ready");
    io::stdout().flush().unwrap();
}

fn main() {
    let action = std::env::args().nth(1).unwrap();
    if action == "invalid_timeout" {
        assert!(
            matches!(provider::open_binary(Duration::ZERO), Err(e) if e.kind() == io::ErrorKind::InvalidInput)
        );
        assert!(
            matches!(unbound::open_binary(Duration::from_millis(100)), Err(e) if e.kind() == io::ErrorKind::Unsupported)
        );
        return;
    }
    if action == "setup_failure" {
        assert!(provider::open_binary(Duration::from_millis(100)).is_err());
        // Failed descriptor setup drops the already-raw owner, which restores
        // the terminal and permits another owner after the injected failure.
        drop(provider::open_binary(Duration::from_millis(100)).unwrap());
        return;
    }

    let mut console = provider::open_binary(Duration::from_millis(120)).unwrap();
    assert_eq!(console.read(&mut []).unwrap(), 0);
    assert_eq!(console.write(&[]).unwrap(), 0);
    assert!(
        matches!(provider::open_binary(Duration::from_millis(120)), Err(e) if e.kind() == io::ErrorKind::WouldBlock)
    );
    ready();
    match action.as_str() {
        "echo" => {
            let mut data = [0; 256];
            console.read_exact(&mut data).unwrap();
            assert!(data.iter().copied().eq(0..=255));
            console.write_all(&data).unwrap();
            console.flush().unwrap();
        }
        "timeout" => {
            let start = Instant::now();
            assert_eq!(
                console.read(&mut [0]).unwrap_err().kind(),
                io::ErrorKind::TimedOut
            );
            assert!(start.elapsed() >= Duration::from_millis(100));
            assert!(start.elapsed() < Duration::from_millis(700));
        }
        "write_timeout" => {
            let data = [0x55; 256];
            let mut total = 0;
            let start = Instant::now();
            loop {
                match console.write(&data) {
                    Ok(count) => total += count,
                    Err(error) => {
                        assert_eq!(error.kind(), io::ErrorKind::TimedOut);
                        break;
                    }
                }
                assert!(total < 1024 * 1024, "PTY did not exert backpressure");
                assert!(start.elapsed() < Duration::from_secs(2));
            }
            assert!(total > 0);
        }
        "disconnect" => {
            assert!(matches!(console.read(&mut [0]), Err(e) if e.raw_os_error() == Some(5)));
            drop(console);
            assert!(provider::open_binary(Duration::from_millis(120)).is_err());
            return;
        }
        _ => panic!("unknown action"),
    }
    drop(console);
    // Confirm the original owner has released its lease after restoring raw
    // flags, then exercise reopening and dropping the ordinary console too.
    drop(provider::open().unwrap());
}
