use super::*;
use std::collections::VecDeque;
use std::io::Cursor;
use std::sync::atomic::{AtomicUsize, Ordering};

fn request(product: Product) -> ArtifactRequest {
    ArtifactRequest {
        format: FormatId(*b"ALT1"),
        product,
        horizon_days: if product == Product::Live { 0 } else { 3 },
        max_bytes: 4096,
    }
}

fn response(request: ArtifactRequest, body: &[u8]) -> Vec<u8> {
    let mut bytes = b"NXA1\0".to_vec();
    bytes.extend_from_slice(&request.format.0);
    bytes.push(product_byte(request.product));
    bytes.extend_from_slice(&1_700_000_000_123i64.to_be_bytes());
    bytes.extend_from_slice(&26u32.to_be_bytes());
    bytes.extend_from_slice(&(body.len() as u32).to_be_bytes());
    bytes.extend_from_slice(body);
    bytes
}

struct Stream {
    input: Cursor<Vec<u8>>,
    output: Vec<u8>,
    chunk: usize,
    writes: VecDeque<io::ErrorKind>,
    reads: VecDeque<io::ErrorKind>,
    block_flush: bool,
    operations: usize,
    largest_read: usize,
}

impl Stream {
    fn new(bytes: Vec<u8>, chunk: usize) -> Self {
        Self {
            input: Cursor::new(bytes),
            output: Vec::new(),
            chunk,
            writes: VecDeque::new(),
            reads: VecDeque::new(),
            block_flush: false,
            operations: 0,
            largest_read: 0,
        }
    }
}

impl Read for Stream {
    fn read(&mut self, output: &mut [u8]) -> io::Result<usize> {
        self.operations += 1;
        self.largest_read = self.largest_read.max(output.len());
        if let Some(error) = self.reads.pop_front() {
            return Err(error.into());
        }
        let length = self.chunk.min(output.len());
        self.input.read(&mut output[..length])
    }
}

impl Write for Stream {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.operations += 1;
        if let Some(error) = self.writes.pop_front() {
            return Err(error.into());
        }
        let length = self.chunk.min(bytes.len());
        self.output.extend_from_slice(&bytes[..length]);
        Ok(length)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.operations += 1;
        if std::mem::take(&mut self.block_flush) {
            return Err(io::ErrorKind::WouldBlock.into());
        }
        Ok(())
    }
}

fn finish(
    download: &mut AssistanceDownload,
    stream: &mut Stream,
) -> io::Result<DownloadedAssistance> {
    for tick in 0..5000 {
        let before = stream.operations;
        let result = download.poll(stream, || 100 + tick * 10);
        assert!(stream.operations - before <= 1);
        if let Some(result) = result? {
            return match result {
                AssistanceReply::Available(received) => Ok(received),
                AssistanceReply::Unavailable => Err(io::ErrorKind::NotFound.into()),
            };
        }
    }
    panic!("bounded download did not finish")
}

#[test]
fn request_wire_and_product_limits_are_explicit() {
    assert_eq!(
        request(Product::Predicted).encode().unwrap(),
        *b"NXA1ALT1\x01\x03\x00\x10\x00"
    );
    for (product, horizon, max_bytes) in [
        (Product::Live, 1, 4096),
        (Product::Predicted, 0, 4096),
        (Product::Live, 0, 0),
        (Product::Live, 0, MAX_ARTIFACT_BYTES + 1),
    ] {
        let invalid = ArtifactRequest {
            product,
            horizon_days: horizon,
            max_bytes,
            ..request(product)
        };
        assert!(AssistanceDownload::new(Some(invalid)).is_err());
    }
    assert!(ArtifactRequest {
        max_bytes: MAX_ARTIFACT_BYTES,
        ..request(Product::Live)
    }
    .encode()
    .is_ok());
    assert!(ArtifactRequest {
        horizon_days: 255,
        ..request(Product::Predicted)
    }
    .encode()
    .is_ok());
}

#[test]
fn opaque_live_and_predicted_downloads_survive_fragmented_transport() {
    // Not a receiver frame or invented orbital data: this exercises the opaque transport.
    let body: Vec<u8> = (0..2301).map(|value| value as u8).collect();
    for product in [Product::Live, Product::Predicted] {
        for chunk in [1, 7, 1024, 4096] {
            let query = request(product);
            let mut stream = Stream::new(response(query, &body), chunk);
            stream
                .writes
                .extend([io::ErrorKind::WouldBlock, io::ErrorKind::Interrupted]);
            stream
                .reads
                .extend([io::ErrorKind::WouldBlock, io::ErrorKind::Interrupted]);
            stream.block_flush = true;
            let mut download = AssistanceDownload::new(Some(query)).unwrap();
            let received = finish(&mut download, &mut stream).unwrap();
            assert_eq!(stream.output, query.encode().unwrap());
            let artifact = received.artifact.as_ref().unwrap();
            assert_eq!(artifact.format, query.format);
            assert_eq!(artifact.product, product);
            assert_eq!(&*artifact.data, body);
            assert_eq!(received.started_us, 100);
            assert!(received.received_us > received.started_us);
            assert_eq!(received.time.unix_time_ms, 1_700_000_000_123);
            assert_eq!(received.time.uncertainty, Duration::from_millis(26));
            assert!(stream.largest_read <= 1024);
            let operations = stream.operations;
            assert!(download.poll(&mut stream, || unreachable!()).is_err());
            assert_eq!(stream.operations, operations);
        }
    }
}

#[test]
fn time_only_download_shares_the_bounded_transport_and_terminal_contract() {
    let mut response = b"NXT1\0".to_vec();
    response.extend_from_slice(&1_700_000_000_123i64.to_be_bytes());
    response.extend_from_slice(&26u32.to_be_bytes());
    for chunk in [1, 7, 1024] {
        let mut stream = Stream::new(response.clone(), chunk);
        stream.writes.push_back(io::ErrorKind::WouldBlock);
        stream.reads.push_back(io::ErrorKind::Interrupted);
        stream.block_flush = true;
        let mut download = AssistanceDownload::new(None).unwrap();
        let received = finish(&mut download, &mut stream).unwrap();
        assert!(received.artifact.is_none());
        assert_eq!(received.time.unix_time_ms, 1_700_000_000_123);
        assert_eq!(received.time.uncertainty, Duration::from_millis(26));
        assert_eq!(received.started_us, 100);
        assert!(received.received_us > received.started_us);
        assert_eq!(stream.output, b"NXT1\0\0\0\0\0\0\0\0\0");
        let operations = stream.operations;
        assert!(download.poll(&mut stream, || unreachable!()).is_err());
        assert_eq!(stream.operations, operations);
    }

    let mut unavailable = b"NXT1\x01".to_vec();
    unavailable.extend([0; 12]);
    let mut stream = Stream::new(unavailable, 17);
    let mut download = AssistanceDownload::new(None).unwrap();
    assert!(
        matches!(finish(&mut download, &mut stream), Err(error) if error.kind() == io::ErrorKind::NotFound)
    );
    let operations = stream.operations;
    assert!(download.poll(&mut stream, || unreachable!()).is_err());
    assert_eq!(stream.operations, operations);
}

#[test]
fn invalid_headers_fail_before_any_body_read() {
    let query = request(Product::Live);
    let good = response(query, b"opaque");
    let mut headers = Vec::new();
    for position in [0, 5, 9] {
        let mut bytes = good.clone();
        bytes[position] ^= 1;
        headers.push(bytes);
    }
    for size in [0u32, 4097, u32::MAX] {
        let mut bytes = good.clone();
        bytes[22..26].copy_from_slice(&size.to_be_bytes());
        headers.push(bytes);
    }
    let mut unavailable = good.clone();
    unavailable[4] = 1;
    unavailable[10..26].fill(0);
    headers.push(unavailable);
    for bytes in headers {
        let mut stream = Stream::new(bytes, 4096);
        let mut download = AssistanceDownload::new(Some(query)).unwrap();
        assert!(finish(&mut download, &mut stream).is_err());
        assert_eq!(stream.input.position(), ARTIFACT_HEADER_BYTES as u64);
        let count = stream.operations;
        assert!(download.poll(&mut stream, || unreachable!()).is_err());
        assert_eq!(stream.operations, count);
    }
}

#[test]
fn truncated_header_body_and_write_zero_are_terminal() {
    let query = request(Product::Predicted);
    let good = response(query, b"opaque bytes");
    for cut in [0, 1, 25, 26, 27, good.len() - 1] {
        let mut stream = Stream::new(good[..cut].to_vec(), 3);
        let mut download = AssistanceDownload::new(Some(query)).unwrap();
        assert!(
            matches!(finish(&mut download, &mut stream), Err(error) if error.kind() == io::ErrorKind::UnexpectedEof)
        );
    }
    let mut stream = Stream::new(good, 0);
    let mut download = AssistanceDownload::new(Some(query)).unwrap();
    assert!(
        matches!(download.poll(&mut stream, || 100), Err(error) if error.kind() == io::ErrorKind::WriteZero)
    );
    assert!(download.poll(&mut stream, || unreachable!()).is_err());
}

struct Directory(PathBuf);
impl Directory {
    fn new() -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let path = std::env::temp_dir().join(format!(
            "nxrs-aiding-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&path).unwrap();
        Self(path)
    }
}
impl Drop for Directory {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn predicted_download_can_be_saved_and_reloaded_without_format_knowledge() {
    let query = request(Product::Predicted);
    let mut stream = Stream::new(response(query, b"opaque predicted package"), 2);
    let received = finish(
        &mut AssistanceDownload::new(Some(query)).unwrap(),
        &mut stream,
    )
    .unwrap();
    let directory = Directory::new();
    let path = directory.0.join("orbits");
    let mut cache = ArtifactCache::new(&path, 4096).unwrap();
    let artifact = received.artifact.unwrap();
    cache.save(&artifact).unwrap();
    let restored = cache.load(&query).unwrap();
    assert_eq!(restored.format, query.format);
    assert_eq!(restored.product, Product::Predicted);
    assert_eq!(restored.data, artifact.data);
    assert!(!directory.0.join("orbits.part").exists());
    assert_eq!(crc32(b"123456789".iter().copied()), 0xcbf4_3926);
}

#[test]
fn cache_rejects_corrupt_partial_oversize_and_incompatible_records() {
    let directory = Directory::new();
    let path = directory.0.join("orbits");
    let mut cache = ArtifactCache::new(&path, 4096).unwrap();
    let query = request(Product::Predicted);
    let artifact = Artifact {
        format: query.format,
        product: query.product,
        data: Box::from(&b"opaque"[..]),
    };
    cache.save(&artifact).unwrap();
    let good = fs::read(&path).unwrap();
    let mut corrupt = good.clone();
    *corrupt.last_mut().unwrap() ^= 1;
    let mut trailing = good.clone();
    trailing.push(0);
    let mut excessive = good.clone();
    excessive[10..14].copy_from_slice(&u32::MAX.to_be_bytes());
    for bytes in [
        good[..1].to_vec(),
        good[..17].to_vec(),
        good[..good.len() - 1].to_vec(),
        corrupt,
        trailing,
        excessive,
    ] {
        fs::write(&path, bytes).unwrap();
        assert!(cache.load(&query).is_err());
    }
    fs::write(&path, good).unwrap();
    assert!(cache
        .load(&ArtifactRequest {
            format: FormatId(*b"OTHR"),
            ..query
        })
        .is_err());
    assert!(cache
        .load(&ArtifactRequest {
            max_bytes: 2,
            ..query
        })
        .is_err());
    assert!(cache.load(&request(Product::Live)).is_err());
}

#[test]
fn failed_cache_replacement_preserves_old_record_and_recovers_stale_temporary() {
    let directory = Directory::new();
    let path = directory.0.join("orbits");
    let temporary = directory.0.join("orbits.part");
    let mut cache = ArtifactCache::new(&path, 32).unwrap();
    let query = request(Product::Predicted);
    let mut artifact = Artifact {
        format: query.format,
        product: query.product,
        data: Box::from(&b"original"[..]),
    };
    cache.save(&artifact).unwrap();
    let old = fs::read(&path).unwrap();
    artifact.product = Product::Live;
    assert!(cache.save(&artifact).is_err());
    assert_eq!(fs::read(&path).unwrap(), old);
    artifact.product = Product::Predicted;
    artifact.data = Box::from(&b"replacement"[..]);
    fs::create_dir(&temporary).unwrap();
    assert!(cache.save(&artifact).is_err());
    assert_eq!(fs::read(&path).unwrap(), old);
    assert!(temporary.is_dir());
    fs::remove_dir(&temporary).unwrap();
    fs::write(&temporary, b"interrupted previous save").unwrap();
    cache.save(&artifact).unwrap();
    assert_eq!(cache.load(&query).unwrap().data, artifact.data);
    assert!(!temporary.exists());

    let directory_path = directory.0.join("occupied");
    fs::create_dir(&directory_path).unwrap();
    assert!(ArtifactCache::new(&directory_path, 32)
        .unwrap()
        .save(&artifact)
        .is_err());
    assert!(!directory.0.join("occupied.part").exists());
}
