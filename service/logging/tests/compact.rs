//! One process owns the real global logger. The independent upstream decoder uses
//! this executable's dictionary. Allocation windows exclude decoding and thread
//! construction, and make no claim about target native mutex/TLS allocation.
#![forbid(unsafe_code)]

use defmt_decoder::{DecodeError, Encoding, Table};
use logging::compact::{self, Batch};
use nxrs_allocation_probe::{begin_measurement, Tracking};
use std::alloc::System;
use std::collections::HashSet;
use std::sync::{
    atomic::{AtomicUsize, Ordering},
    Arc, Barrier,
};
use std::time::{Duration, Instant};

#[global_allocator]
static ALLOCATOR: Tracking<System> = Tracking::new(System);

#[derive(defmt::Format)]
enum Link {
    Online { attempts: u8, registered: bool },
}

fn decode(table: &Table, batch: &Batch) -> Vec<String> {
    assert!(batch.bytes().len() <= compact::BATCH_BYTES);
    assert!(batch.records() <= compact::BATCH_RECORDS);
    assert_eq!(
        batch
            .lengths()
            .iter()
            .map(|&len| len as usize)
            .sum::<usize>(),
        batch.bytes().len()
    );
    let mut offset = 0;
    batch
        .lengths()
        .iter()
        .map(|&len| {
            let record = &batch.bytes()[offset..offset + len as usize];
            offset += len as usize;
            assert_eq!(record.last(), Some(&0), "incomplete encoded record");
            let mut decoder = table.new_stream_decoder();
            decoder.received(record);
            let message = decoder.decode().unwrap().display_message().to_string();
            assert!(matches!(decoder.decode(), Err(DecodeError::UnexpectedEof)));
            message
        })
        .collect()
}

fn drain(table: &Table) -> (Vec<String>, u64) {
    let mut result = Vec::new();
    let mut batch = Batch::new();
    loop {
        assert!(compact::try_drain(&mut batch));
        if batch.records() == 0 {
            return (result, batch.dropped());
        }
        result.extend(decode(table, &batch));
    }
}

fn typed_and_opaque(table: &Table) {
    let before = ALLOCATOR.snapshot();
    logging::trace!("filtered trace");
    logging::debug!("filtered debug");
    logging::info!("link online");
    logging::info!(
        "seq={} sat={} rssi={} uptime={}",
        42u32,
        12u8,
        -73i32,
        10_000_000_001u64
    );
    logging::warn!("lat={} hdop={}", 43.6426f64, 0.85f32);
    logging::info!(
        "state={:?}",
        Link::Online {
            attempts: 3,
            registered: true
        }
    );
    logging::error!("tag={}", "net-ready");
    let after = ALLOCATOR.snapshot();
    after.no_allocator_calls_since(before).unwrap();
    after.report(before, "logging", "typed", "records");
    let (messages, dropped) = drain(table);
    assert_eq!(dropped, 0);
    assert_eq!(
        messages,
        [
            "link online",
            "seq=42 sat=12 rssi=-73 uptime=10000000001",
            "lat=43.6426 hdop=0.85",
            "state=Online { attempts: 3, registered: true }",
            "tag=net-ready",
        ]
    );

    let error = std::io::Error::from(std::io::ErrorKind::WouldBlock);
    let before = ALLOCATOR.snapshot();
    logging::warn!("opaque={}", logging::display(&error));
    logging::error!("opaque={:?}", logging::debug(&error));
    let after = ALLOCATOR.snapshot();
    after.no_allocator_calls_since(before).unwrap();
    after.report(before, "logging", "opaque-error", "records");
    let (messages, dropped) = drain(table);
    assert_eq!(dropped, 0);
    assert_eq!(
        messages,
        [
            format!("opaque={error}"),
            // Defmt's outer debug hint quotes the adapter's preformatted text.
            format!("opaque={:?}", format!("{error:?}")),
        ]
    );
}

fn overload(table: &Table) {
    let payload = [0x55u8; 512];
    logging::info!("oversize={:?}", &payload[..]);
    logging::info!("after oversize");
    let (messages, dropped) = drain(table);
    assert_eq!(messages, ["after oversize"]);
    assert_eq!(dropped, 1);

    for sequence in 0..1000u32 {
        logging::info!("retained={}", sequence);
    }
    let (messages, dropped) = drain(table);
    assert!(!messages.is_empty());
    assert!(messages.len() < 1000);
    assert_eq!(messages.len() as u64 + dropped - 1, 1000);
    for (index, message) in messages.iter().enumerate() {
        assert_eq!(message, &format!("retained={index}"));
    }
    logging::info!("after full store");
    let (messages, next_dropped) = drain(table);
    assert_eq!(messages, ["after full store"]);
    assert_eq!(next_dropped, dropped);
}

struct Paused<'a> {
    entered: &'a Barrier,
    resume: &'a Barrier,
}

impl defmt::Format for Paused<'_> {
    fn format(&self, formatter: defmt::Formatter) {
        // Deliberate fixture-only pause: production formatters may not block.
        self.entered.wait();
        self.resume.wait();
        defmt::write!(formatter, "paused");
    }
}

fn nonblocking_drain(table: &Table) {
    logging::info!("owned snapshot");
    let mut batch = Batch::new();
    assert!(compact::try_drain(&mut batch));
    let before = (
        batch.bytes().to_vec(),
        batch.lengths().to_vec(),
        batch.dropped(),
    );
    let entered = Arc::new(Barrier::new(2));
    let resume = Arc::new(Barrier::new(2));
    let worker = {
        let entered = entered.clone();
        let resume = resume.clone();
        std::thread::spawn(move || {
            logging::info!(
                "{}",
                Paused {
                    entered: &entered,
                    resume: &resume
                }
            )
        })
    };
    entered.wait();
    let (result, received) = std::sync::mpsc::channel();
    let reader = std::thread::spawn(move || {
        let acquired = compact::try_drain(&mut batch);
        result.send((acquired, batch)).unwrap();
    });
    let result = received.recv_timeout(Duration::from_secs(2));
    resume.wait();
    worker.join().unwrap();
    reader.join().unwrap();
    let (acquired, batch) = result.expect("drain waited for producer");
    assert!(!acquired);
    assert_eq!(batch.bytes(), before.0);
    assert_eq!(batch.lengths(), before.1);
    assert_eq!(batch.dropped(), before.2);
    assert_eq!(decode(table, &batch), ["owned snapshot"]);
    assert_eq!(drain(table).0, ["paused"]);
}

struct Recursive;

impl defmt::Format for Recursive {
    fn format(&self, formatter: defmt::Formatter) {
        // Catch inside the outer record so its matching release still runs.
        assert!(std::panic::catch_unwind(|| logging::info!("recursive inner")).is_err());
        defmt::write!(formatter, "recursive acquire rejected");
    }
}

fn reentry(table: &Table) {
    let hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(|_| {}));
    logging::info!("{}", Recursive);
    std::panic::set_hook(hook);
    assert_eq!(drain(table).0, ["recursive acquire rejected"]);
    logging::info!("after recursive acquire");
    assert_eq!(drain(table).0, ["after recursive acquire"]);
}

fn concurrent(table: &Table) {
    let initial_dropped = drain(table).1;
    let start = Arc::new(Barrier::new(5));
    let done = Arc::new(AtomicUsize::new(0));
    let workers = (0..4u8)
        .map(|worker| {
            let start = start.clone();
            let done = done.clone();
            std::thread::spawn(move || {
                compact::initialize();
                start.wait();
                for sequence in 0..128u32 {
                    logging::info!("worker={} sequence={}", worker, sequence);
                }
                done.fetch_add(1, Ordering::Release);
            })
        })
        .collect::<Vec<_>>();
    start.wait();
    let deadline = Instant::now() + Duration::from_secs(10);
    let mut messages = Vec::new();
    let mut batch = Batch::new();
    while done.load(Ordering::Acquire) != 4 {
        assert!(Instant::now() < deadline, "concurrent logging stalled");
        if compact::try_drain(&mut batch) {
            messages.extend(decode(table, &batch));
        }
        std::thread::yield_now();
    }
    for worker in workers {
        worker.join().unwrap();
    }
    let (remaining, dropped) = drain(table);
    messages.extend(remaining);
    assert!(!messages.is_empty());
    assert_eq!(messages.len() as u64 + dropped - initial_dropped, 512);
    let valid = (0..4)
        .flat_map(|worker| {
            (0..128).map(move |sequence| format!("worker={worker} sequence={sequence}"))
        })
        .collect::<HashSet<_>>();
    let mut unique = HashSet::new();
    for message in messages {
        assert!(
            valid.contains(&message),
            "corrupt or interleaved record: {message}"
        );
        assert!(unique.insert(message), "duplicate record");
    }
    println!(
        "CONCURRENCY_RESULT decoded={} dropped={}",
        unique.len(),
        dropped - initial_dropped
    );
}

fn main() {
    begin_measurement();
    let elf = std::fs::read(std::env::current_exe().unwrap()).unwrap();
    let table = Table::parse(&elf)
        .unwrap()
        .expect("missing final ELF dictionary");
    assert_eq!(table.encoding(), Encoding::Rzcobs);
    compact::initialize();
    typed_and_opaque(&table);
    overload(&table);
    nonblocking_drain(&table);
    reentry(&table);
    concurrent(&table);
    println!("COMPACT_LOG_RESULT typed=5 opaque=2 overflow=pass contention=pass reentry=pass concurrency=pass");
}
