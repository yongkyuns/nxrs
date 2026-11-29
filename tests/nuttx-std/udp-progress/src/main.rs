//! Exercise native UDP progress with an up, deliberately unread raw TUN.
#[cfg(not(target_os = "nuttx"))]
fn main() {
    eprintln!("udp_progress requires its isolated NuttX qualification image");
    std::process::exit(2);
}

#[cfg(target_os = "nuttx")]
fn main() {
    target::run();
}

#[cfg(target_os = "nuttx")]
mod target {
    use std::fs::{File, OpenOptions};
    use std::io::{ErrorKind, Read, Write};
    use std::net::{Ipv4Addr, SocketAddr, UdpSocket};
    use std::os::fd::AsRawFd;
    use std::time::{Duration, Instant};

    const ADDRESS: [u8; 4] = [192, 0, 2, 2];
    const PEER: [u8; 4] = [192, 0, 2, 1];
    const PORT: u16 = 123;
    const SEED: [u8; 48] = [0x51; 48];
    const PAYLOAD: [u8; 48] = [0x52; 48];
    const RECOVERED: [u8; 48] = [0x53; 48];
    const CALL_LIMIT: Duration = Duration::from_millis(100);
    const WAIT: Duration = Duration::from_secs(2);

    unsafe extern "C" {
        fn udp_progress_tun(fd: i32, address: *const u8, peer: *const u8) -> i32;
        fn udp_progress_readable(fd: i32) -> i32;
    }

    fn open_tun() -> File {
        let tun = OpenOptions::new()
            .read(true)
            .write(true)
            .open("/dev/tun")
            .unwrap();
        // SAFETY: the live file and both four-byte arrays outlive this call.
        assert_eq!(
            unsafe { udp_progress_tun(tun.as_raw_fd(), ADDRESS.as_ptr(), PEER.as_ptr()) },
            0
        );
        tun
    }

    fn readable(tun: &File) -> bool {
        // SAFETY: the helper only polls this borrowed live descriptor.
        let result = unsafe { udp_progress_readable(tun.as_raw_fd()) };
        assert!(result >= 0, "TUN readiness failed");
        result != 0
    }

    fn wait_readable(tun: &File) {
        let until = Instant::now() + WAIT;
        while !readable(tun) {
            assert!(Instant::now() < until, "TUN did not receive output");
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    fn socket(port: u16) -> UdpSocket {
        let socket = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, port)).unwrap();
        socket.set_nonblocking(true).unwrap();
        socket.connect((Ipv4Addr::from(PEER), PORT)).unwrap();
        socket
    }

    fn bounded(start: Instant, operation: &str) -> u32 {
        let elapsed = start.elapsed();
        assert!(elapsed < CALL_LIMIT, "{operation} waited: {elapsed:?}");
        elapsed.subsec_micros()
    }

    fn checksum(header: &[u8]) -> u16 {
        let mut sum = 0_u32;
        for pair in header.chunks_exact(2) {
            sum += u32::from(u16::from_be_bytes([pair[0], pair[1]]));
        }
        while sum > 0xffff {
            sum = (sum & 0xffff) + (sum >> 16);
        }
        !(sum as u16)
    }

    fn packet(tun: &mut File, payload: &[u8; 48], port: u16) -> [u8; 76] {
        wait_readable(tun);
        let mut bytes = [0; 77];
        assert_eq!(tun.read(&mut bytes).unwrap(), 76);
        assert_eq!(bytes[0], 0x45); // IPv4, no options.
        assert_eq!(u16::from_be_bytes([bytes[2], bytes[3]]), 76);
        assert_eq!(bytes[9], 17); // UDP.
        assert_eq!(checksum(&bytes[..20]), 0);
        assert_eq!(bytes[12..16], ADDRESS);
        assert_eq!(bytes[16..20], PEER);
        assert_eq!(u16::from_be_bytes([bytes[20], bytes[21]]), port);
        assert_eq!(u16::from_be_bytes([bytes[22], bytes[23]]), PORT);
        assert_eq!(u16::from_be_bytes([bytes[24], bytes[25]]), 56);
        assert_eq!(&bytes[28..76], payload);
        bytes[..76].try_into().unwrap()
    }

    fn empty(tun: &mut File) {
        assert!(!readable(tun), "cancelled socket retained queued output");
        assert_eq!(
            tun.read(&mut [0; 77]).unwrap_err().kind(),
            ErrorKind::WouldBlock
        );
    }

    pub fn run() {
        let negative = match std::env::args().nth(1).as_deref() {
            Some("pass") => false,
            Some("negative") => true,
            _ => panic!("select pass or negative"),
        };
        println!("UDP_PROGRESS_BEGIN");
        let mut tun = open_tun();
        let seed = socket(0);
        let seed_port = seed.local_addr().unwrap().port();
        assert_eq!(seed.send(&SEED).unwrap(), SEED.len());
        // POLLIN proves that TUN already holds one packet, without draining it.
        // The driver cannot accept another packet until this owner reads it.
        wait_readable(&tun);
        drop(seed);
        println!("UDP_PROGRESS_TUN_HELD");

        let sender = socket(0);
        let port = sender.local_addr().unwrap().port();
        println!("UDP_PROGRESS_SEND_BEGIN");
        let start = Instant::now();
        let first = sender.send(&PAYLOAD);
        assert!(
            !negative,
            "unbuffered send unexpectedly returned: {first:?}"
        );
        let mut send_us = bounded(start, "send");
        assert_eq!(first.unwrap(), PAYLOAD.len());
        let mut queued = 1;
        loop {
            assert!(queued < 8, "UDP write storage was not bounded");
            let start = Instant::now();
            let result = sender.send(&PAYLOAD);
            send_us = send_us.max(bounded(start, "send"));
            match result {
                Ok(count) => {
                    assert_eq!(count, PAYLOAD.len());
                    queued += 1;
                }
                Err(error) => {
                    assert_eq!(error.kind(), ErrorKind::WouldBlock);
                    break;
                }
            }
        }
        // The runner compares this count with the admitted fixed pool. The
        // seed was handed to TUN first, so none of these heads can progress.
        let start = Instant::now();
        let result = sender.recv_from(&mut [0; 49]);
        let recv_us = bounded(start, "receive");
        assert_eq!(result.unwrap_err().kind(), ErrorKind::WouldBlock);
        println!("UDP_PROGRESS_CHECK queue-full-and-receive");

        let start = Instant::now();
        drop(sender);
        let mut close_us = bounded(start, "close with queued output");
        // Socket close cancels its queue; it cannot retract the independent
        // seed already handed to TUN. Account for that packet before reuse.
        packet(&mut tun, &SEED, seed_port);
        empty(&mut tun);
        let recovered = socket(port);
        assert_eq!(recovered.local_addr().unwrap().port(), port);
        println!("UDP_PROGRESS_CHECK cancel-and-rebind");

        assert_eq!(recovered.send(&RECOVERED).unwrap(), RECOVERED.len());
        let mut reply = packet(&mut tun, &RECOVERED, port);
        reply[12..16].copy_from_slice(&PEER);
        reply[16..20].copy_from_slice(&ADDRESS);
        reply[20..22].copy_from_slice(&PORT.to_be_bytes());
        reply[22..24].copy_from_slice(&port.to_be_bytes());
        reply[26..28].fill(0); // IPv4 permits an absent UDP checksum.
        reply[10..12].fill(0);
        let sum = checksum(&reply[..20]);
        reply[10..12].copy_from_slice(&sum.to_be_bytes());
        assert_eq!(tun.write(&reply).unwrap(), reply.len());
        let until = Instant::now() + WAIT;
        let mut bytes = [0; 49];
        loop {
            match recovered.recv_from(&mut bytes) {
                Ok((count, source)) => {
                    assert_eq!(source, SocketAddr::from((Ipv4Addr::from(PEER), PORT)));
                    assert_eq!(&bytes[..count], &RECOVERED);
                    break;
                }
                Err(error) => {
                    assert_eq!(error.kind(), ErrorKind::WouldBlock);
                    assert!(Instant::now() < until, "UDP reply did not arrive");
                    std::thread::sleep(Duration::from_millis(1));
                }
            }
        }
        drop(recovered);
        // Drain all fixture-owned packets before releasing the native TUN.
        empty(&mut tun);
        let start = Instant::now();
        drop(tun);
        close_us = close_us.max(bounded(start, "TUN release"));
        drop(open_tun());
        println!("UDP_PROGRESS_CHECK echo-and-release");
        println!("UDP_PROGRESS_TIMING queued={queued} send_us={send_us} recv_us={recv_us} close_us={close_us}");
        println!("UDP_PROGRESS_COMPLETE");
    }
}
