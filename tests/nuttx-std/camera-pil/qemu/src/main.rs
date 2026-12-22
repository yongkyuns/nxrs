//! Camera software-path qualification with an actual NuttX TCP peer.
#[path = "../../src/replay.rs"]
mod replay;

use camera::{Camera, FrameSelection, STREAM_BUDGET};
use replay::{Clip, FORMAT, FRAME_BYTES, Replay};
use std::{
    io::{BufRead, BufReader, Read, Write},
    net::{Ipv4Addr, TcpListener, TcpStream},
    sync::mpsc,
    time::{Duration, Instant},
};

const BYTES: usize = STREAM_BUDGET.jpeg_bytes;
const CLIP: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/recording.bin"));
const COUNT: usize = 40;

// Only the native recording clock/report ABI is replaced in this fixture.
#[unsafe(no_mangle)]
extern "C" fn pil_epoch(epoch_ms: u64) -> u64 {
    println!("PIL_QEMU_EPOCH epoch_ms={epoch_ms}");
    epoch_ms * 1000
}
#[unsafe(no_mangle)]
extern "C" fn pil_metrics(_: u64, _: u64, _: u64, _: u64, _: u64) {}

fn recording() -> Clip<'static> {
    let field = |i: usize| u32::from_le_bytes(CLIP[i..i + 4].try_into().unwrap()) as usize;
    assert_eq!(&CLIP[..8], b"NXRSCAM3");
    assert_eq!(
        (field(8), field(12), field(16)),
        (usize::from(FORMAT.width), usize::from(FORMAT.height), 17)
    );
    let frames = field(20);
    let unique = field(24);
    let offset = field(28);
    assert!((1..=68).contains(&frames) && (1..=frames).contains(&unique));
    assert!(offset >= 32 + frames && offset + unique * FRAME_BYTES == CLIP.len());
    let clip = Clip {
        pixels: &CLIP[offset..],
        indices: &CLIP[32..32 + frames],
    };
    assert!(clip.indices.iter().all(|&i| usize::from(i) < unique));
    clip
}

fn checked<T, E: std::fmt::Debug>(stage: &str, result: Result<T, E>) -> T {
    match result {
        Ok(value) => value,
        Err(error) => {
            println!("PIL_QEMU_FAIL stage={stage} error={error:?}");
            std::process::exit(1);
        }
    }
}

fn receive(address: std::net::SocketAddr, images: mpsc::SyncSender<usize>, preview: bool) {
    let mut socket = checked("connect", TcpStream::connect(address));
    println!("PIL_QEMU_CONNECTED");
    checked(
        "read timeout",
        socket.set_read_timeout(Some(Duration::from_secs(5))),
    );
    checked(
        "send request",
        socket.write_all(b"GET /stream HTTP/1.1\r\nHost: localhost\r\n\r\n"),
    );
    let mut input = BufReader::new(socket);
    let mut line = String::with_capacity(128);
    let mut bytes = vec![0; BYTES];
    let mut encoded = String::with_capacity(BYTES * 2);
    let mut previous = 0;
    let mut delivered = 0;
    while delivered < COUNT {
        let mut length = None;
        let mut sequence = None;
        let mut capture_ms = None;
        loop {
            line.clear();
            if checked("read header", input.read_line(&mut line)) == 0 {
                println!("PIL_QEMU_FAIL unexpected EOF delivered={delivered}");
                std::process::exit(1);
            }
            if delivered == 0 {
                println!("PIL_QEMU_HEADER {}", line.trim_end());
            }
            if let Some(v) = line.strip_prefix("Content-Length: ") {
                length = Some(v.trim().parse::<usize>().unwrap());
            }
            if let Some(v) = line.strip_prefix("X-Sequence: ") {
                sequence = Some(v.trim().parse::<u64>().unwrap());
            }
            if let Some(v) = line.strip_prefix("X-Capture-Ms: ") {
                capture_ms = Some(v.trim().parse::<u64>().unwrap());
            }
            if line == "\r\n" && length.is_some() && sequence.is_some() {
                break;
            }
        }
        let length = length.unwrap();
        let sequence = sequence.unwrap();
        assert!(sequence > previous && (4..=BYTES).contains(&length));
        checked("receive jpeg", input.read_exact(&mut bytes[..length]));
        assert_eq!(&bytes[..2], &[0xff, 0xd8]);
        assert_eq!(&bytes[length - 2..length], &[0xff, 0xd9]);
        previous = sequence;
        // Retain actual compressed frames and source timestamps for host decode.
        if preview || delivered % 7 == 0 {
            encoded.clear();
            const HEX: &[u8; 16] = b"0123456789abcdef";
            for &byte in &bytes[..length] {
                encoded.push(HEX[(byte >> 4) as usize] as char);
                encoded.push(HEX[(byte & 15) as usize] as char);
            }
            println!(
                "PIL_JPEG sequence={sequence} capture_ms={} data={encoded}",
                capture_ms.unwrap()
            );
        }
        delivered += 1;
    }
    images.send(delivered).unwrap();
}

fn main() {
    let mut args = std::env::args().skip(1);
    let preview = args.next().as_deref() == Some("preview");
    let quality = if preview {
        args.next().expect("preview quality").parse().unwrap()
    } else {
        81
    };
    println!(
        "PIL_QEMU_BEGIN width={} height={} jpeg_bytes={BYTES}",
        FORMAT.width, FORMAT.height
    );
    let mut source = camera::encode_jpeg(Replay::new(recording()));
    source
        .set_frame_selection(FrameSelection::LatestReady)
        .unwrap();
    source
        .set_jpeg_quality(camera::JpegQuality::new(quality).unwrap())
        .unwrap();
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let address = listener.local_addr().unwrap();
    println!("PIL_QEMU_LISTENER address={address}");
    let mut live = home_cam::LiveCamera::<_, BYTES, _>::new(
        source,
        listener,
        vec![0; BYTES],
        vec![0; BYTES],
        vec![0; BYTES],
        stream_service::Options::default(),
    )
    .unwrap();
    live.start(FORMAT.width, FORMAT.height).unwrap();
    let (send, recv) = mpsc::sync_channel(1);
    let worker = std::thread::Builder::new()
        .stack_size(32768)
        .spawn(move || receive(address, send, preview))
        .unwrap();
    let origin = Instant::now();
    loop {
        let elapsed = origin.elapsed();
        assert!(elapsed < Duration::from_secs(30), "stream did not progress");
        checked("poll camera", live.poll(elapsed.as_millis() as u64, true));
        if let Ok(count) = recv.try_recv() {
            assert_eq!(count, COUNT);
            let stats = live.stats();
            assert!(stats.captured >= COUNT as u64);
            println!(
                "PIL_QEMU_PASS delivered={count} captured={} elapsed_ms={}",
                stats.captured,
                elapsed.as_millis()
            );
            break;
        }
        std::thread::sleep(Duration::from_millis(2));
    }
    worker.join().unwrap();
    live.stop().unwrap();
    println!("PIL_QEMU_STOPPED");
}
