//! Independent loopback peer and real time HAL; one caller, no test worker.
#[cfg(not(target_os = "nuttx"))]
fn main() {
    eprintln!("ntp_test requires its isolated NuttX QEMU image");
    std::process::exit(2);
}

#[cfg(target_os = "nuttx")]
fn main() {
    target::run();
}

#[cfg(target_os = "nuttx")]
mod target {
    use std::io::ErrorKind;
    use std::net::{Ipv4Addr, SocketAddr, UdpSocket};
    use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
    use time::Control;
    use time_sync::ntp::{Config, Error, Query};
    use time_sync::{Controller, Epoch, InitialTime, Observation, Policy, Source, State};

    const SEED: u64 = 6_942_585_600; // 2190: more than half an NTP era from startup.
    const PAUSE: Duration = Duration::from_millis(1);
    const RESOLUTION: Duration = Duration::from_micros(100);

    fn utc(origin: Instant, at: Instant) -> SystemTime {
        UNIX_EPOCH + Duration::from_secs(SEED) + at.duration_since(origin)
    }

    // This test encoder does not call production NTP helpers. The peer's UTC
    // depends only on an arbitrary fixed epoch and monotonic elapsed time.
    fn stamp(time: SystemTime) -> [u8; 8] {
        let elapsed = time.duration_since(UNIX_EPOCH).unwrap();
        let seconds = (elapsed.as_secs() + 2_208_988_800) as u32;
        let fraction = ((u64::from(elapsed.subsec_nanos()) << 32) / 1_000_000_000) as u32;
        let mut out = [0; 8];
        out[..4].copy_from_slice(&seconds.to_be_bytes());
        out[4..].copy_from_slice(&fraction.to_be_bytes());
        out
    }

    fn reply(request: &[u8; 48], origin: Instant) -> [u8; 48] {
        let now = utc(origin, Instant::now());
        let mut packet = [0; 48];
        packet[0] = 0x24; // LI=0, version=4, server mode.
        packet[1] = 1;
        packet[3] = (-20_i8) as u8;
        packet[8..12].copy_from_slice(&65_u32.to_be_bytes()); // ~1 ms dispersion.
        packet[12..16].copy_from_slice(b"LOCL");
        packet[16..24].copy_from_slice(&stamp(now - Duration::from_secs(1)));
        packet[24..32].copy_from_slice(&request[40..48]);
        packet[32..40].copy_from_slice(&stamp(now));
        packet[40..48].copy_from_slice(&stamp(now));
        packet
    }

    fn start(
        socket: UdpSocket,
        peer: &UdpSocket,
        epoch: Epoch,
        nonce: u8,
        timeout: Duration,
    ) -> Query {
        Query::start(
            socket,
            peer.local_addr().unwrap(),
            0,
            epoch,
            [nonce; 8],
            Config {
                timeout,
                era_pivot: UNIX_EPOCH + Duration::from_secs(SEED),
                drift_ppm: 10,
                clock_resolution: RESOLUTION,
            },
        )
        .unwrap()
    }

    fn request(peer: &UdpSocket, query: &mut Query, nonce: u8) -> ([u8; 48], SocketAddr) {
        let mut packet = [0; 49];
        loop {
            match peer.recv_from(&mut packet) {
                Ok((48, address)) => {
                    assert_eq!(packet[0], 0x23);
                    assert_eq!(&packet[1..40], &[0; 39]);
                    assert_eq!(&packet[40..48], &[nonce; 8]);
                    return (packet[..48].try_into().unwrap(), address);
                }
                Err(error) if error.kind() == ErrorKind::WouldBlock => {
                    assert!(query.poll().unwrap().is_none());
                    std::thread::sleep(PAUSE);
                }
                result => panic!("unexpected request: {result:?}"),
            }
        }
    }

    fn finish(query: &mut Query, origin: Instant) -> Observation {
        let observation = loop {
            if let Some(observation) = query.poll().unwrap() {
                break observation;
            }
            std::thread::sleep(PAUSE);
        };
        assert!(query.deadline().is_none());
        assert!(matches!(query.poll(), Err(Error::Completed)));
        let expected = utc(origin, observation.at);
        let error = observation
            .utc
            .duration_since(expected)
            .unwrap_or_else(|error| error.duration());
        assert!(error <= observation.uncertainty + RESOLUTION);
        observation
    }

    fn pending(query: &mut Query, deadline: Option<Instant>) {
        for _ in 0..5 {
            std::thread::sleep(PAUSE);
            assert!(query.poll().unwrap().is_none());
            assert_eq!(query.deadline(), deadline);
        }
    }

    fn exchange(peer: &UdpSocket, origin: Instant, epoch: Epoch, nonce: u8) -> Observation {
        let socket = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        socket.set_nonblocking(true).unwrap();
        let other = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let mut guessed = [0; 48];
        guessed[40..].copy_from_slice(&[nonce; 8]);
        let queued = reply(&guessed, origin);
        other
            .send_to(&queued, socket.local_addr().unwrap())
            .unwrap();
        let until = Instant::now() + Duration::from_secs(1);
        loop {
            match socket.peek_from(&mut [0; 49]) {
                Ok((48, sender)) => {
                    assert_eq!(sender, other.local_addr().unwrap());
                    break;
                }
                Err(error) if error.kind() == ErrorKind::WouldBlock => {
                    assert!(Instant::now() < until, "foreign packet was not queued");
                    std::thread::sleep(PAUSE);
                }
                result => panic!("unexpected queued packet: {result:?}"),
            }
        }
        let mut query = start(socket, peer, epoch, nonce, Duration::from_secs(1));
        let deadline = query.deadline();
        // Pinned NuttX retains pre-connect read-ahead. This valid, matching
        // cookie must be rejected by the query's explicit source-address guard.
        assert!(query.poll().unwrap().is_none());
        assert_eq!(query.deadline(), deadline);
        let (request, client) = request(peer, &mut query, nonce);
        let mut wrong = reply(&request, origin);
        wrong[24] ^= 1;
        assert_eq!(peer.send_to(&wrong, client).unwrap(), wrong.len());
        pending(&mut query, deadline);

        let foreign = reply(&request, origin);
        assert_eq!(other.send_to(&foreign, client).unwrap(), foreign.len());
        pending(&mut query, deadline);
        drop(other);

        let mut oversized = [0xa5; 64];
        oversized[..48].copy_from_slice(&reply(&request, origin));
        assert_eq!(peer.send_to(&oversized, client).unwrap(), oversized.len());
        pending(&mut query, deadline);

        let valid = reply(&request, origin);
        assert_eq!(peer.send_to(&valid, client).unwrap(), valid.len());
        finish(&mut query, origin)
    }

    fn timeout(peer: &UdpSocket, origin: Instant, epoch: Epoch, noise: bool) {
        let nonce = if noise { 4 } else { 3 };
        let socket = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let mut query = start(socket, peer, epoch, nonce, Duration::from_millis(30));
        let deadline = query.deadline().unwrap();
        let (request, client) = request(peer, &mut query, nonce);
        let mut wrong = reply(&request, origin);
        wrong[24] ^= 1;
        let mut iterations = 0;
        loop {
            if noise {
                assert_eq!(peer.send_to(&wrong, client).unwrap(), wrong.len());
            }
            iterations += 1;
            match query.poll() {
                Ok(None) => assert_eq!(query.deadline(), Some(deadline)),
                Err(Error::Timeout) => break,
                result => panic!("unexpected timeout result: {result:?}"),
            }
            assert!(iterations < 1_000, "query failed to expire");
            std::thread::sleep(PAUSE);
        }
        assert!(Instant::now() >= deadline);
        assert!(query.deadline().is_none());
        assert!(matches!(query.poll(), Err(Error::Completed)));
    }

    pub fn run() {
        println!("NTP_BEGIN");
        println!(
            "NTP_LAYOUT query_bytes={} receive_bytes=49",
            std::mem::size_of::<Query>()
        );
        let peer = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        peer.set_nonblocking(true).unwrap();
        let origin = Instant::now();
        let mut clock = time::open().unwrap();
        clock.set(UNIX_EPOCH + Duration::from_secs(1)).unwrap();
        let policy = Policy {
            accuracy: Duration::from_millis(200),
            refresh_interval: Duration::from_secs(30),
            max_holdover: Duration::from_secs(60),
            max_slew_time: Duration::from_secs(10),
            clock_resolution: RESOLUTION,
            drift_ppm: 10,
        };
        let mut controller = Controller::new(
            clock,
            policy,
            [Source { priority: 1 }],
            InitialTime::Unknown,
        )
        .unwrap();
        assert_eq!(controller.poll().unwrap().state, State::Unknown);
        let sample = exchange(&peer, origin, controller.epoch(), 1);
        assert!(SystemTime::now() < UNIX_EPOCH + Duration::from_secs(SEED));
        controller.observe(sample).unwrap();
        assert_eq!(controller.poll().unwrap().state, State::Synchronized);
        assert!(SystemTime::now() >= UNIX_EPOCH + Duration::from_secs(SEED));
        println!("NTP_CHECK bootstrap-and-packet-admission");

        timeout(&peer, origin, controller.epoch(), false);
        timeout(&peer, origin, controller.epoch(), true);
        println!("NTP_CHECK silence-and-noise-deadline");

        let old_epoch = controller.epoch();
        let socket = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let mut old = start(socket, &peer, old_epoch, 5, Duration::from_secs(1));
        let (request, client) = request(&peer, &mut old, 5);
        controller.suspend().unwrap();
        let new_epoch = controller.resume().unwrap();
        assert_ne!(new_epoch, old_epoch);
        assert_eq!(controller.poll().unwrap().state, State::Holdover);
        let delayed = reply(&request, origin);
        peer.send_to(&delayed, client).unwrap();
        let old_sample = finish(&mut old, origin);
        assert!(matches!(
            controller.observe(old_sample),
            Err(time_sync::Error::WrongEpoch)
        ));
        drop(old);
        let fresh = exchange(&peer, origin, new_epoch, 6);
        controller.observe(fresh).unwrap();
        assert_eq!(controller.poll().unwrap().state, State::Synchronized);
        println!("NTP_CHECK resume-epoch-and-fresh-sync");
        println!("NTP_COMPLETE");
    }
}
