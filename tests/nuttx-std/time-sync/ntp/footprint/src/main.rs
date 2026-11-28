//! Matched UDP/NTP client; no peer, formatting, or lifecycle instrumentation.
use std::hint::black_box;
use std::net::{Ipv4Addr, SocketAddr, UdpSocket};
use std::time::{Duration, UNIX_EPOCH};
use time_sync::{Controller, Epoch, InitialTime, Policy, Source};

fn main() {
    if !run() {
        std::process::exit(1);
    }
}

fn run() -> bool {
    let Ok(clock) = time::open() else {
        return false;
    };
    let policy = Policy {
        accuracy: Duration::from_millis(100),
        refresh_interval: Duration::from_secs(30),
        max_holdover: Duration::from_secs(60),
        max_slew_time: Duration::from_secs(10),
        clock_resolution: Duration::from_micros(100),
        drift_ppm: 10,
    };
    let Ok(controller) = Controller::new(
        clock,
        policy,
        [Source { priority: 1 }],
        InitialTime::Unknown,
    ) else {
        return false;
    };
    let Ok(socket) = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)) else {
        return false;
    };
    let peer = black_box(SocketAddr::from((Ipv4Addr::LOCALHOST, 123)));
    let nonce = black_box([37; 8]);
    sample(socket, peer, black_box(controller.epoch()), nonce)
}

#[cfg(feature = "ntp")]
fn sample(socket: UdpSocket, peer: SocketAddr, epoch: Epoch, nonce: [u8; 8]) -> bool {
    use time_sync::ntp::{Config, Query};

    let config = Config {
        timeout: Duration::from_millis(100),
        era_pivot: UNIX_EPOCH + Duration::from_secs(1_800_000_000),
        drift_ppm: 10,
        clock_resolution: Duration::from_micros(100),
    };
    let Ok(mut query) = Query::start(socket, peer, 0, epoch, nonce, config) else {
        return false;
    };
    for _ in 0..2 {
        black_box(query.deadline());
        let _ = black_box(query.poll());
        std::thread::sleep(Duration::from_millis(1));
    }
    true
}

#[cfg(not(feature = "ntp"))]
fn sample(socket: UdpSocket, peer: SocketAddr, epoch: Epoch, nonce: [u8; 8]) -> bool {
    black_box((epoch, UNIX_EPOCH + Duration::from_secs(1_800_000_000)));
    if socket.set_nonblocking(true).is_err() || socket.connect(peer).is_err() {
        return false;
    }
    let mut packet = [0; 48];
    packet[0] = 0x23;
    packet[40..].copy_from_slice(&nonce);
    if socket.send(&packet).is_err() {
        return false;
    }
    let mut received = [0; 49];
    for _ in 0..2 {
        let _ = black_box(socket.recv_from(&mut received));
        black_box(&received);
        std::thread::sleep(Duration::from_millis(1));
    }
    true
}
