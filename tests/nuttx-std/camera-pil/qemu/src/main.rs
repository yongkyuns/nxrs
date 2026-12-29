//! Camera software-path qualification with an actual NuttX TCP peer.
#[path = "../../src/replay.rs"]
mod replay;

use camera::{Camera, FrameSelection, STREAM_BUDGET};
use replay::{Clip, Replay, FORMAT, FRAME_BYTES};
use std::{
    io::{BufRead, BufReader, Read, Write},
    net::{Ipv4Addr, TcpListener, TcpStream},
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc, Arc,
    },
    time::{Duration, Instant},
};

const BYTES: usize = STREAM_BUDGET.jpeg_bytes;
const CLIP: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/recording.bin"));
const COUNT: usize = 20;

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

// Keep the model boundary deterministic. The actual detector worker, temporal
// policy, publication encoding, JPEG pipeline and TCP server are unchanged.
struct Model {
    failing: Arc<AtomicBool>,
    recovering: u8,
}

impl detector::Detector for Model {
    fn capabilities(&self) -> detector::Capabilities {
        detector::Capabilities::presence(96, 96)
    }

    fn detect(
        &mut self,
        image: detector::Image<'_>,
    ) -> Result<detector::DetectionResult, detector::DeviceError> {
        assert_eq!((image.width, image.height), (FORMAT.width, FORMAT.height));
        assert!(!image.bytes.is_empty());
        if self.failing.load(Ordering::Acquire) {
            self.recovering = 15;
            return Err(detector::DeviceError::Model);
        }
        // Model a delayed recovery in completed inference calls, not a
        // sleep or a presumed number of rendered frames.
        if self.recovering > 0 {
            self.recovering -= 1;
            return Err(detector::DeviceError::Model);
        }
        Ok(detector::DetectionResult::presence(detector::Score::new(
            900,
        )?))
    }
}

fn receive(
    address: std::net::SocketAddr,
    images: mpsc::SyncSender<(usize, u64, u64)>,
    preview: bool,
    wait_for_disconnect: bool,
) {
    let mut socket = checked("connect", TcpStream::connect(address));
    println!("PIL_QEMU_CONNECTED");
    checked(
        "read timeout",
        socket.set_read_timeout(Some(Duration::from_secs(5))),
    );
    checked(
        "send request",
        socket.write_all(b"GET /stream?metadata=1 HTTP/1.1\r\nHost: localhost\r\n\r\n"),
    );
    let mut input = BufReader::new(socket);
    let mut line = String::with_capacity(128);
    let mut bytes = vec![0; BYTES];
    let mut encoded = String::with_capacity(BYTES * 2);
    let mut previous = 0;
    let mut first = 0;
    let mut delivered = 0;
    let mut saw_person = false;
    // Video and inference are independent workers. Require both observations
    // even if the detector's confirmation arrives after the first 20 images.
    // The owner's deadline bounds the whole session.
    while delivered < COUNT || !saw_person {
        let mut length = None;
        let mut sequence = None;
        let mut capture_ms = None;
        let mut metadata = false;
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
            if line.starts_with("Content-Type: application/vnd.nxrs.detection+json") {
                metadata = true;
            }
            if line == "\r\n" && metadata {
                let count = length.take().unwrap();
                assert!(count <= bytes.len());
                checked("receive detection", input.read_exact(&mut bytes[..count]));
                let source = person_detection::wire::Source::decode(&bytes[..count]).unwrap();
                saw_person |= source.presence == person_detection::Presence::Person;
                metadata = false;
            } else if line == "\r\n" && length.is_some() && sequence.is_some() {
                break;
            }
        }
        let length = length.unwrap();
        let sequence = sequence.unwrap();
        assert!(sequence > previous && (4..=BYTES).contains(&length));
        checked("receive jpeg", input.read_exact(&mut bytes[..length]));
        assert_eq!(&bytes[..2], &[0xff, 0xd8]);
        assert_eq!(&bytes[length - 2..length], &[0xff, 0xd9]);
        if delivered == 0 {
            first = sequence;
        }
        previous = sequence;
        // Retain actual compressed frames and source timestamps for host decode.
        if preview || (delivered < COUNT && delivered % 7 == 0) {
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
    println!(
        "PIL_QEMU_SESSION delivered={delivered} first={first} last={previous} detection=person"
    );
    images.send((delivered, first, previous)).unwrap();
    if wait_for_disconnect {
        // A client that stays connected must receive EOF when the network
        // owner reports loss, rather than keeping an old session alive.
        loop {
            match input.read(&mut bytes) {
                Ok(0) => break,
                Ok(_) => {}
                Err(error) if error.kind() == std::io::ErrorKind::ConnectionReset => break,
                Err(error) => panic!("old client did not close: {error}"),
            }
        }
        println!("PIL_QEMU_OLD_CLIENT_CLOSED");
    }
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
        media_stream::Options::default(),
    )
    .unwrap();
    let failing = Arc::new(AtomicBool::new(false));
    let model = failing.clone();
    live.attach_detection(
        person_detection::Session::start(
            person_detection::WorkerOptions {
                frame_capacity: BYTES,
                sample_interval_ms: 100,
                stack_bytes: 32768,
            },
            person_detection::Policy::default(),
            move || {
                Ok(Model {
                    failing: model,
                    recovering: 0,
                })
            },
        )
        .unwrap(),
    )
    .unwrap();
    live.start(FORMAT.width, FORMAT.height).unwrap();
    let origin = Instant::now();
    let mut last_sequence = 0;
    let mut total_delivered = 0;
    for phase in 0..2 {
        let (send, recv) = mpsc::sync_channel(1);
        let worker = std::thread::Builder::new()
            .stack_size(32768)
            .spawn(move || receive(address, send, preview, phase == 0))
            .unwrap();
        loop {
            let elapsed = origin.elapsed();
            assert!(elapsed < Duration::from_secs(30), "stream did not progress");
            checked("poll camera", live.poll(elapsed.as_millis() as u64, true));
            if let Ok((count, first, last)) = recv.try_recv() {
                assert!(count >= COUNT);
                total_delivered += count;
                assert!(first > last_sequence);
                last_sequence = last;
                break;
            }
            std::thread::sleep(Duration::from_millis(2));
        }
        if phase == 0 {
            let before = live.stats().captured;
            failing.store(true, Ordering::Release);
            let offline = Instant::now();
            loop {
                checked(
                    "offline capture",
                    live.poll(origin.elapsed().as_millis() as u64, false),
                );
                let snapshot = live.detection().unwrap().snapshot();
                if live.stats().captured >= before + 3
                    && snapshot.worker.failures > 0
                    && snapshot.presence == person_detection::Presence::Unavailable
                {
                    break;
                }
                assert!(
                    offline.elapsed() < Duration::from_secs(5),
                    "offline pipeline stalled"
                );
                std::thread::sleep(Duration::from_millis(2));
            }
            println!(
                "PIL_QEMU_OFFLINE_CAPTURE before={before} after={} detection=unavailable",
                live.stats().captured
            );
            failing.store(false, Ordering::Release);
        }
        worker.join().unwrap();
    }
    let stats = live.stats();
    // The second receiver may start with the most recently captured offline
    // frame. The three offline captures are independently asserted above.
    assert!(stats.captured >= (total_delivered + 2) as u64);
    assert!(stats.stream.accepted >= 2 && stats.stream.disconnected >= 1);
    assert_eq!(
        live.detection().unwrap().snapshot().presence,
        person_detection::Presence::Person
    );
    println!(
        "PIL_QEMU_PASS delivered={} captured={} elapsed_ms={}",
        total_delivered,
        stats.captured,
        origin.elapsed().as_millis()
    );
    live.stop().unwrap();
    println!("PIL_QEMU_STOPPED");
}
