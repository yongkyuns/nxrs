use std::{
    io,
    net::{Ipv4Addr, SocketAddr, UdpSocket},
    thread,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use time_sync::{
    ntp::{Config, Error, Query},
    Controller, Epoch, InitialTime, Observation, Policy, Source,
};

const BUDGET: Duration = Duration::from_secs(3);
const SOURCE: usize = 1;
const NONCE: [u8; 8] = *b"request1";
// 2190-01-01 00:00:00.5 UTC, deliberately more than half an NTP era from
// host realtime. The wire seconds below are this timestamp modulo one era.
const SERVER_TIME: Duration = Duration::new(6_942_585_600, 500_000_000);
const WIRE_SECONDS: u32 = 561_639_808;

struct NoClockMutation;

impl time::Control for NoClockMutation {
    fn capabilities(&self) -> time::Capabilities {
        time::Capabilities {
            slew_rate_ppm: None,
        }
    }

    fn set(&mut self, _: SystemTime) -> Result<(), time::Error> {
        panic!("the sampler must never mutate a clock")
    }

    fn replace_adjustment(&mut self, _: i64) -> Result<i64, time::Error> {
        panic!("the sampler must never mutate a clock")
    }

    fn pending_adjustment(&mut self) -> Result<i64, time::Error> {
        panic!("this step-only control has no adjustment")
    }
}

fn controller() -> Controller<NoClockMutation, 2> {
    Controller::new(
        NoClockMutation,
        Policy {
            accuracy: Duration::from_secs(10),
            refresh_interval: Duration::from_secs(60),
            max_holdover: Duration::from_secs(3600),
            max_slew_time: Duration::from_secs(60),
            clock_resolution: Duration::from_micros(1),
            drift_ppm: 25,
        },
        [Source { priority: 0 }; 2],
        InitialTime::Preserve,
    )
    .unwrap()
}

fn socket() -> UdpSocket {
    let socket = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    // Bound fixture receives, including a regression that leaves the query
    // socket blocking. Query::start must override this with nonblocking mode.
    socket.set_read_timeout(Some(BUDGET)).unwrap();
    socket
}

fn config(timeout: Duration) -> Config {
    Config {
        timeout,
        era_pivot: UNIX_EPOCH + SERVER_TIME,
        drift_ppm: 25,
        clock_resolution: Duration::from_micros(1),
    }
}

fn begin(
    socket: UdpSocket,
    server: &UdpSocket,
    epoch: Epoch,
    nonce: [u8; 8],
    timeout: Duration,
) -> (Query, SocketAddr) {
    let address = socket.local_addr().unwrap();
    let query = Query::start(
        socket,
        server.local_addr().unwrap(),
        SOURCE,
        epoch,
        nonce,
        config(timeout),
    )
    .unwrap();
    let mut request = [0; 49];
    let (size, sender) = server.recv_from(&mut request).unwrap();
    assert_eq!(sender, address);
    assert_eq!(size, 48);
    assert_eq!(request[0], 0x23);
    assert_eq!(&request[40..48], &nonce);
    (query, address)
}

fn reply(nonce: [u8; 8]) -> [u8; 48] {
    let mut packet = [0; 48];
    packet[0] = 0x24; // NTPv4 server, no leap warning.
    packet[1] = 2;
    packet[3] = (-30i8) as u8;
    packet[24..32].copy_from_slice(&nonce);
    for start in [16, 32, 40] {
        packet[start..start + 4].copy_from_slice(&WIRE_SECONDS.to_be_bytes());
        packet[start + 4..start + 8].copy_from_slice(&0x8000_0000u32.to_be_bytes());
    }
    packet
}

fn finish(query: &mut Query) -> Result<Observation, Error> {
    let limit = Instant::now() + BUDGET;
    loop {
        match query.poll()? {
            Some(observation) => return Ok(observation),
            None => {
                assert!(Instant::now() < limit, "query did not finish");
                thread::yield_now();
            }
        }
    }
}

fn assert_completed(query: &mut Query) {
    assert_eq!(query.deadline(), None);
    assert!(matches!(query.poll(), Err(Error::Completed)));
}

fn assert_server_time(observation: Observation) {
    let delta = observation
        .utc
        .duration_since(UNIX_EPOCH + SERVER_TIME)
        .unwrap();
    assert!(delta < BUDGET);
    assert!(!observation.uncertainty.is_zero());
}

#[test]
fn invalid_configuration_cannot_emit_a_request() {
    let controller = controller();
    let server = socket();
    let valid = config(BUDGET);
    for (nonce, config) in [
        ([0; 8], valid),
        (NONCE, config(Duration::ZERO)),
        (
            NONCE,
            Config {
                clock_resolution: Duration::ZERO,
                ..valid
            },
        ),
        (
            NONCE,
            Config {
                drift_ppm: 1_000_000,
                ..valid
            },
        ),
        (NONCE, config(Duration::MAX)),
    ] {
        let result = Query::start(
            socket(),
            server.local_addr().unwrap(),
            SOURCE,
            controller.epoch(),
            nonce,
            config,
        );
        assert!(matches!(result, Err(Error::InvalidConfig)), "{result:?}");
    }
    server.set_nonblocking(true).unwrap();
    let error = server.recv_from(&mut [0; 48]).unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::WouldBlock);
}

#[test]
fn explicit_era_produces_one_observation_at_receipt() {
    let controller = controller();
    let server = socket();
    let (mut query, address) = begin(socket(), &server, controller.epoch(), NONCE, BUDGET);
    assert!(query.poll().unwrap().is_none());
    server.send_to(&reply(NONCE), address).unwrap();
    let before = Instant::now();
    let observation = finish(&mut query).unwrap();
    assert_eq!(observation.source, SOURCE);
    assert_eq!(observation.epoch, controller.epoch());
    assert!(observation.at >= before && observation.at <= Instant::now());
    assert_server_time(observation);
    assert_completed(&mut query);

    server.set_nonblocking(true).unwrap();
    let error = server.recv_from(&mut [0; 48]).unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::WouldBlock);
}

#[test]
fn unrelated_and_oversized_packets_do_not_complete_or_extend_the_query() {
    let controller = controller();
    let server = socket();
    let (mut query, address) = begin(socket(), &server, controller.epoch(), NONCE, BUDGET);
    let deadline = query.deadline();
    // An incorrect acceptance remains visible even if the packet arrives only
    // during finish(): these replies claim a UTC day after the valid reply.
    let mut unwanted = reply(NONCE);
    for start in [32, 40] {
        unwanted[start..start + 4].copy_from_slice(&(WIRE_SECONDS + 86_400).to_be_bytes());
    }
    socket().send_to(&unwanted, address).unwrap();
    assert!(query.poll().unwrap().is_none());
    assert_eq!(query.deadline(), deadline);

    unwanted[24..32].copy_from_slice(b"obsolete");
    server.send_to(&unwanted, address).unwrap();
    assert!(query.poll().unwrap().is_none());
    assert_eq!(query.deadline(), deadline);

    unwanted[24..32].copy_from_slice(&NONCE);
    let mut oversized = [0; 49];
    oversized[..48].copy_from_slice(&unwanted);
    server.send_to(&oversized, address).unwrap();
    assert!(query.poll().unwrap().is_none());
    assert_eq!(query.deadline(), deadline);

    server.send_to(&reply(NONCE), address).unwrap();
    assert_server_time(finish(&mut query).unwrap());
    assert_completed(&mut query);
}

#[test]
fn queued_foreign_reply_is_rejected_even_when_the_nonce_matches() {
    let controller = controller();
    let server = socket();
    let client = socket();
    let foreign = socket();
    foreign
        .send_to(&reply(NONCE), client.local_addr().unwrap())
        .unwrap();
    // A fresh dedicated socket can receive unsolicited traffic before start.
    // Connecting UDP does not necessarily discard already queued datagrams.
    let (_, queued_peer) = client.peek_from(&mut [0; 48]).unwrap();
    assert_eq!(queued_peer, foreign.local_addr().unwrap());
    let (mut query, address) = begin(client, &server, controller.epoch(), NONCE, BUDGET);
    let deadline = query.deadline();
    assert!(query.poll().unwrap().is_none());
    assert_eq!(query.deadline(), deadline);
    server.send_to(&reply(NONCE), address).unwrap();
    assert_server_time(finish(&mut query).unwrap());
    assert_completed(&mut query);
}

#[test]
fn silence_and_noise_expire_at_the_original_deadline() {
    let controller = controller();
    for noisy in [false, true] {
        let server = socket();
        let (mut query, address) = begin(
            socket(),
            &server,
            controller.epoch(),
            NONCE,
            Duration::from_millis(500),
        );
        let deadline = query.deadline();
        let limit = Instant::now() + BUDGET;
        loop {
            if noisy {
                server.send_to(&reply(*b"obsolete"), address).unwrap();
            }
            match query.poll() {
                Ok(None) => {
                    assert_eq!(query.deadline(), deadline);
                    assert!(Instant::now() < limit, "traffic extended the deadline");
                    thread::yield_now();
                }
                Err(Error::Timeout) => {
                    assert!(Instant::now() >= deadline.unwrap());
                    break;
                }
                result => panic!("unexpected result: {result:?}"),
            }
        }
        assert_completed(&mut query);
    }
}

#[test]
fn drop_releases_the_socket_and_restart_rejects_the_previous_cookie() {
    let controller = controller();
    let server = socket();
    let (query, address) = begin(socket(), &server, controller.epoch(), NONCE, BUDGET);
    drop(query);

    let replacement = UdpSocket::bind(address).unwrap();
    replacement.set_read_timeout(Some(BUDGET)).unwrap();
    let fresh_nonce = *b"request2";
    let (mut query, reused) = begin(
        replacement,
        &server,
        controller.epoch(),
        fresh_nonce,
        BUDGET,
    );
    assert_eq!(reused, address);
    let deadline = query.deadline();
    let mut stale = reply(NONCE);
    for start in [32, 40] {
        stale[start..start + 4].copy_from_slice(&(WIRE_SECONDS + 86_400).to_be_bytes());
    }
    server.send_to(&stale, address).unwrap();
    assert!(query.poll().unwrap().is_none());
    assert_eq!(query.deadline(), deadline);
    server.send_to(&reply(fresh_nonce), address).unwrap();
    assert_server_time(finish(&mut query).unwrap());
    assert_completed(&mut query);
}

#[test]
fn matching_kiss_of_death_is_terminal_without_time_fields() {
    let controller = controller();
    for code in [*b"RATE", *b"DENY", *b"RSTR"] {
        let server = socket();
        let (mut query, address) = begin(socket(), &server, controller.epoch(), NONCE, BUDGET);
        let mut packet = [0; 48];
        packet[0] = 0xe4; // KoD leap state and timestamps are not time evidence.
        packet[2] = 7;
        packet[12..16].copy_from_slice(&code);
        packet[24..32].copy_from_slice(&NONCE);
        server.send_to(&packet, address).unwrap();
        match (code, finish(&mut query)) {
            (code, Err(Error::RateLimited { minimum_interval })) if &code == b"RATE" => {
                assert_eq!(minimum_interval, Duration::from_secs(128));
            }
            (code, Err(Error::Denied)) if &code == b"DENY" || &code == b"RSTR" => {}
            (_, result) => panic!("unexpected KoD result: {result:?}"),
        }
        assert_completed(&mut query);
    }
}

#[test]
fn result_keeps_the_epoch_captured_before_resume() {
    let mut controller = controller();
    let old_epoch = controller.epoch();
    let server = socket();
    let (mut query, address) = begin(socket(), &server, old_epoch, NONCE, BUDGET);
    controller.suspend().unwrap();
    assert_ne!(controller.resume().unwrap(), old_epoch);
    server.send_to(&reply(NONCE), address).unwrap();
    let observation = finish(&mut query).unwrap();
    assert_eq!(observation.epoch, old_epoch);
    assert!(matches!(
        controller.observe(observation),
        Err(time_sync::Error::WrongEpoch)
    ));
}
