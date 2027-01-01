//! A full-sized generated image exercises reception without retaining input.
use firmware_update::Upload;
use nxrs_allocation_probe::{begin_measurement, Tracking};
use std::alloc::System;
use std::io::{self, Read, Write};
use std::time::Duration;

#[global_allocator]
static ALLOCATOR: Tracking<System> = Tracking::new(System);

struct Peer<R> {
    input: R,
    reply: [u8; 12],
    written: usize,
}
impl<R: Read> Read for Peer<R> {
    fn read(&mut self, bytes: &mut [u8]) -> io::Result<usize> {
        self.input.read(bytes)
    }
}
impl<R> Write for Peer<R> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        let count = (&mut self.reply[self.written..]).write(bytes)?;
        self.written += count;
        Ok(count)
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

fn peer(length: u32, received: u32, tail: &'static [u8]) -> impl Read + Write {
    Peer {
        input: io::Cursor::new(length.to_be_bytes())
            .chain(io::repeat(42).take(u64::from(received)))
            .chain(tail),
        reply: [0; 12],
        written: 0,
    }
}

fn stage(source: &mut dyn Read, length: u32) -> io::Result<u32> {
    let mut block = [0; 256];
    let mut remaining = length;
    while remaining != 0 {
        let count = remaining.min(256) as usize;
        source.read_exact(&mut block[..count])?;
        assert!(block[..count].iter().all(|byte| *byte == 42));
        remaining -= count as u32;
    }
    assert_eq!(source.read(&mut block)?, 0);
    Ok(length)
}

fn main() {
    const LENGTH: u32 = 1_800_000;
    begin_measurement();
    let upload = Upload::new(LENGTH, Duration::from_secs(5)).unwrap();
    let before = ALLOCATOR.snapshot();
    let upload = upload.renew().unwrap();
    assert!(upload
        .receive(&mut peer(LENGTH, LENGTH / 4, &[]), |_, _, _| Ok(()), stage)
        .is_err());
    assert!(!upload.ready());
    upload
        .receive(
            &mut peer(LENGTH, LENGTH, b"DONECMIT"),
            |_, _, _| Ok(()),
            stage,
        )
        .unwrap();
    assert!(upload.ready());
    let after = ALLOCATOR.snapshot();
    after.no_allocator_calls_since(before).unwrap();
    assert_eq!(upload.into_staged().unwrap(), LENGTH);
    after.report(
        before,
        "firmware-update",
        "streaming",
        "interrupted-and-complete",
    );
}
