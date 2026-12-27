//! Deterministic in-process peer with independent frame bytes and credits.
use super::*;
use recording::Gap;
use std::collections::VecDeque;

fn id(value: u32) -> Peer {
    NonZeroU32::new(value).unwrap()
}

struct TestPeer {
    authenticated: Option<Peer>,
    input: VecDeque<u8>,
    output: Vec<u8>,
    input_limit: usize,
    output_limit: usize,
    credit: usize,
    flush_ready: bool,
    replace_on_read: Option<Peer>,
    retirements: usize,
}

impl TestPeer {
    fn new(peer: Option<Peer>) -> Self {
        Self {
            authenticated: peer,
            input: VecDeque::new(),
            output: Vec::new(),
            input_limit: usize::MAX,
            output_limit: usize::MAX,
            credit: usize::MAX,
            flush_ready: true,
            replace_on_read: None,
            retirements: 0,
        }
    }

    fn replace(&mut self, peer: Peer) {
        self.authenticated = Some(peer);
        self.input.clear();
        self.output.clear();
        self.credit = usize::MAX;
    }
}

impl PeerIo for TestPeer {
    fn poll(&mut self, _: Instant) -> io::Result<()> {
        Ok(())
    }
    fn peer(&self) -> Option<Peer> {
        self.authenticated
    }
    fn read(&mut self, bytes: &mut [u8]) -> io::Result<usize> {
        let count = self.input_limit.min(bytes.len()).min(self.input.len());
        if count == 0 {
            return Err(io::ErrorKind::WouldBlock.into());
        }
        for byte in &mut bytes[..count] {
            *byte = self.input.pop_front().unwrap();
        }
        if let Some(peer) = self.replace_on_read.take() {
            self.authenticated = Some(peer);
        }
        Ok(count)
    }
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        let count = self.output_limit.min(bytes.len()).min(self.credit);
        if count == 0 {
            return Err(io::ErrorKind::WouldBlock.into());
        }
        self.credit -= count;
        self.output.extend_from_slice(&bytes[..count]);
        Ok(count)
    }
    fn flush(&mut self) -> io::Result<()> {
        if self.flush_ready {
            Ok(())
        } else {
            Err(io::ErrorKind::WouldBlock.into())
        }
    }
    fn retire(&mut self) {
        self.authenticated = None;
        self.input.clear();
        self.retirements += 1;
    }
}

// These peer fixtures construct and decode bytes without production wire
// helpers, independently checking kind, version, size, sequence and offsets.
fn packet(kind: u8, sequence: u32, body: &[u8]) -> Vec<u8> {
    let mut out = vec![0x4e, 0x57, 1, kind];
    out.extend_from_slice(&(body.len() as u16).to_le_bytes());
    out.extend_from_slice(&sequence.to_le_bytes());
    out.extend_from_slice(body);
    out
}

fn frames(mut bytes: &[u8]) -> Vec<(u8, u32, &[u8])> {
    let mut result = Vec::new();
    while !bytes.is_empty() {
        assert_eq!(&bytes[..3], &[0x4e, 0x57, 1]);
        let size = u16::from_le_bytes([bytes[4], bytes[5]]) as usize;
        let sequence = u32::from_le_bytes(bytes[6..10].try_into().unwrap());
        let end = 10 + size;
        result.push((bytes[3], sequence, &bytes[10..end]));
        bytes = &bytes[end..];
    }
    result
}

fn meta(first_sample: u64) -> RecordMeta {
    RecordMeta {
        stream_id: 8,
        first_sample,
        sample_count: 320,
        missing_before: Gap::None,
        timestamp_us: 125_000 + first_sample * 62,
        payload_format: 1,
        payload_version: 1,
    }
}

fn reference_metadata(first_sample: u64) -> Vec<u8> {
    let mut out = 8u64.to_le_bytes().to_vec();
    out.extend_from_slice(&first_sample.to_le_bytes());
    out.extend_from_slice(&(125_000 + first_sample * 62).to_le_bytes());
    out.extend_from_slice(&320u32.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(&[1, 0, 1, 0]);
    out
}

const CURSOR: Cursor = Cursor {
    history_id: 31,
    record_id: 7,
};

fn reference_position(cursor: Cursor, offset: u32) -> Vec<u8> {
    let mut out = cursor.history_id.to_le_bytes().to_vec();
    out.extend_from_slice(&cursor.record_id.to_le_bytes());
    out.extend_from_slice(&offset.to_le_bytes());
    out
}

fn receive(
    transfer: &mut Transfer,
    peer: &mut TestPeer,
    now: Instant,
    bytes: &[u8],
) -> Result<Vec<Control>, Error> {
    peer.input.extend(bytes);
    let mut controls = Vec::new();
    for _ in 0..512 {
        if let Some(control) = transfer.service_peer(peer, now)?.control {
            controls.push(control);
        }
        if peer.input.is_empty() {
            return Ok(controls);
        }
    }
    panic!("bounded receive did not progress");
}

fn drain(transfer: &mut Transfer, peer: &mut TestPeer, now: Instant) -> Result<(), Error> {
    for _ in 0..512 {
        transfer.service_peer(peer, now)?;
        if !transfer.control.busy() && !transfer.live_pending() && !transfer.history.busy() {
            return Ok(());
        }
    }
    panic!("bounded writes did not progress");
}

#[test]
fn unauthenticated_and_stale_lifetimes_never_use_the_wire() {
    let now = Instant::now();
    let mut transfer = Transfer::default();
    let mut peer = TestPeer::new(None);
    peer.input.extend(packet(1, 1, b"command"));
    transfer.service_peer(&mut peer, now).unwrap();
    assert!(peer.output.is_empty());
    assert!(!peer.input.is_empty());
    assert_eq!(
        transfer.offer_control(id(1), b"reply", now),
        Err(OfferError::StalePeer)
    );
    peer.replace(id(1));
    transfer.service_peer(&mut peer, now).unwrap();
    transfer.offer_control(id(1), b"old response", now).unwrap();
    peer.output_limit = 3;
    transfer.service_peer(&mut peer, now).unwrap();
    assert_eq!(peer.output.len(), 3);
    peer.replace(id(2));
    transfer.service_peer(&mut peer, now).unwrap();
    assert!(
        peer.output.is_empty(),
        "old immutable suffix crossed peer replacement"
    );
    assert_eq!(
        transfer.offer_control(id(1), b"late reply", now),
        Err(OfferError::StalePeer)
    );
    transfer.offer_control(id(2), b"fresh", now).unwrap();
    drain(&mut transfer, &mut peer, now).unwrap();
    assert_eq!(peer.output, packet(1, 1, b"fresh"));

    // The transport may retire during a read; the parser must not publish
    // a just-completed command under the new identity.
    peer.input.extend(packet(1, 1, b"bad race"));
    transfer.service_peer(&mut peer, now).unwrap(); // header
    peer.replace_on_read = Some(id(3));
    assert!(matches!(
        transfer.service_peer(&mut peer, now),
        Err(Error::PeerRetired)
    ));
    assert_eq!(transfer.peer(), None);
}

#[test]
fn explicit_retirement_clears_lanes_only_for_the_actual_authenticated_peer() {
    let now = Instant::now();
    let mut transfer = Transfer::default();
    let mut peer = TestPeer::new(Some(id(1)));
    transfer.service_peer(&mut peer, now).unwrap();
    transfer.offer_control(id(1), b"begin", now).unwrap();
    transfer
        .offer_live(
            id(1),
            meta(0),
            &[7; 164],
            now + Duration::from_millis(100),
            now,
        )
        .unwrap();
    peer.output_limit = 3;
    transfer.service_peer(&mut peer, now).unwrap();
    assert!(transfer.control_pending() && transfer.live_pending());
    peer.replace(id(2));
    assert_eq!(
        transfer.retire_expected(&mut peer, id(1)),
        Err(OfferError::StalePeer)
    );
    assert_eq!(peer.retirements, 0);
    assert_eq!(peer.peer(), Some(id(2)));
    transfer.service_peer(&mut peer, now).unwrap();
    peer.input.extend(packet(1, 1, b"fragment"));
    transfer.service_peer(&mut peer, now).unwrap();
    assert!(transfer.incoming_pending());
    transfer.offer_control(id(2), b"current", now).unwrap();
    transfer
        .offer_live(
            id(2),
            meta(0),
            &[7; 164],
            now + Duration::from_millis(100),
            now,
        )
        .unwrap();
    assert_eq!(transfer.retire_expected(&mut peer, id(2)), Ok(()));
    assert_eq!(peer.retirements, 1);
    assert_eq!(peer.peer(), None);
    assert_eq!(transfer.peer(), None);
    assert_eq!(transfer.next_deadline(), None);
    assert!(!transfer.control_pending() && !transfer.live_pending());
    assert!(!transfer.incoming_pending());
    assert_eq!(
        transfer.offer_control(id(2), b"old", now),
        Err(OfferError::StalePeer)
    );
}

#[test]
fn split_control_replies_and_replay_are_checked_on_the_actual_owner() {
    let now = Instant::now();
    let mut transfer = Transfer::default();
    let mut peer = TestPeer::new(Some(id(20)));
    peer.input_limit = 3;
    peer.output_limit = 7;
    let control = receive(&mut transfer, &mut peer, now, &packet(1, 3, b"timer"))
        .unwrap()
        .pop()
        .unwrap();
    assert_eq!(control.peer, id(20));
    assert_eq!(control.id, 3);
    assert_eq!(control.payload(), b"timer");
    let response = [3, 0, 0, 0, 7]; // scripted product reply to request 3
    assert_eq!(transfer.offer_control(control.peer, &response, now), Ok(1));
    drain(&mut transfer, &mut peer, now).unwrap();
    assert_eq!(peer.output, packet(1, 1, &response));
    assert!(matches!(
        receive(&mut transfer, &mut peer, now, &packet(1, 3, b"timer")),
        Err(Error::Replay)
    ));
    assert_eq!(peer.retirements, 1);
}

#[test]
fn history_waits_for_exact_ack_and_live_control_have_priority() {
    let now = Instant::now();
    let mut transfer = Transfer::default();
    let mut peer = TestPeer::new(Some(id(10)));
    peer.output_limit = 17;
    receive(
        &mut transfer,
        &mut peer,
        now,
        &packet(2, 1, &reference_position(CURSOR, 0)),
    )
    .unwrap();
    assert!(transfer.history_pending());
    let demand = transfer.take_history_request().unwrap();
    assert_eq!(demand.cursor, CURSOR);
    assert_eq!(demand.offset, 0);
    assert!(transfer.take_history_request().is_none());
    let data: Vec<u8> = (0..450).map(|v| v as u8).collect();
    let record = Record {
        cursor: CURSOR,
        meta: meta(0),
        len: data.len(),
    };
    transfer.offer_history(demand, record, &data).unwrap();
    transfer.offer_control(id(10), b"ready", now).unwrap();
    transfer
        .offer_live(
            id(10),
            meta(0),
            &[7; 164],
            now + Duration::from_millis(200),
            now,
        )
        .unwrap();
    assert_eq!(
        transfer.offer_live(
            id(10),
            meta(320),
            &[8; 164],
            now + Duration::from_millis(200),
            now
        ),
        Err(OfferError::Busy)
    );
    peer.credit = 0;
    transfer.service_peer(&mut peer, now).unwrap();
    assert!(peer.output.is_empty());
    peer.credit = usize::MAX;
    drain(&mut transfer, &mut peer, now).unwrap();
    let parsed = frames(&peer.output);
    assert_eq!(parsed.iter().map(|v| v.0).collect::<Vec<_>>(), [1, 4, 5]);
    assert_eq!(parsed[0], (1, 1, b"ready".as_slice()));
    let mut live = reference_metadata(0);
    live.extend_from_slice(&[7; 164]);
    assert_eq!(parsed[1], (4, 0, live.as_slice()));
    let mut record_body = reference_position(CURSOR, 0);
    record_body.extend_from_slice(&450u32.to_le_bytes());
    record_body.extend(reference_metadata(0));
    record_body.extend_from_slice(&data[..196]);
    assert_eq!(parsed[2], (5, 1, record_body.as_slice()));
    assert!(transfer.take_history_request().is_none()); // no ACK yet
    assert!(transfer.history_pending());

    // A blocked ACK leaves both independent live/control lanes available.
    peer.output.clear();
    transfer.offer_control(id(10), b"still ready", now).unwrap();
    transfer
        .offer_live(
            id(10),
            meta(320),
            &[8; 164],
            now + Duration::from_millis(200),
            now,
        )
        .unwrap();
    drain(&mut transfer, &mut peer, now).unwrap();
    assert_eq!(
        frames(&peer.output).iter().map(|v| v.0).collect::<Vec<_>>(),
        [1, 4]
    );

    receive(
        &mut transfer,
        &mut peer,
        now,
        &packet(3, 1, &reference_position(CURSOR, 196)),
    )
    .unwrap();
    let demand = transfer.take_history_request().unwrap();
    assert_eq!(demand.offset, 196);
    assert_eq!(
        transfer.offer_history(demand, Record { len: 449, ..record }, &data[..449]),
        Err(OfferError::Invalid)
    );
    transfer.offer_history(demand, record, &data).unwrap();
    peer.output.clear();
    transfer.service_peer(&mut peer, now).unwrap();
    assert_eq!(peer.output.len(), 17);
    peer.replace(id(11));
    transfer.service_peer(&mut peer, now).unwrap();
    assert!(peer.output.is_empty());
    assert!(!transfer.history_pending());
    assert_eq!(
        transfer.offer_history(demand, record, &data),
        Err(OfferError::StalePeer)
    );

    // Fresh authenticated peer explicitly resumes at its last verified offset.
    receive(
        &mut transfer,
        &mut peer,
        now,
        &packet(2, 1, &reference_position(CURSOR, 196)),
    )
    .unwrap();
    let demand = transfer.take_history_request().unwrap();
    transfer.offer_history(demand, record, &data).unwrap();
    drain(&mut transfer, &mut peer, now).unwrap();
    let mut remaining = reference_position(CURSOR, 196);
    remaining.extend_from_slice(&450u32.to_le_bytes());
    remaining.extend(reference_metadata(0));
    remaining.extend_from_slice(&data[196..392]);
    assert_eq!(frames(&peer.output), [(5, 1, remaining.as_slice())]);
    receive(
        &mut transfer,
        &mut peer,
        now,
        &packet(3, 1, &reference_position(CURSOR, 392)),
    )
    .unwrap();
    let demand = transfer.take_history_request().unwrap();
    transfer.offer_history(demand, record, &data).unwrap();
    peer.output.clear();
    drain(&mut transfer, &mut peer, now).unwrap();
    let mut tail = reference_position(CURSOR, 392);
    tail.extend_from_slice(&450u32.to_le_bytes());
    tail.extend(reference_metadata(0));
    tail.extend_from_slice(&data[392..]);
    assert_eq!(frames(&peer.output), [(5, 1, tail.as_slice())]);
    receive(
        &mut transfer,
        &mut peer,
        now,
        &packet(3, 1, &reference_position(CURSOR, 450)),
    )
    .unwrap();
    assert!(transfer.take_history_request().is_none());
    assert!(!transfer.history_pending());

    // Explicit stale retention response releases the request without exporting bytes.
    let missing = Cursor {
        history_id: 31,
        record_id: 1,
    };
    receive(
        &mut transfer,
        &mut peer,
        now,
        &packet(2, 2, &reference_position(missing, 0)),
    )
    .unwrap();
    let demand = transfer.take_history_request().unwrap();
    transfer
        .offer_history_status(demand, HistoryStatus::Expired)
        .unwrap();
    peer.output.clear();
    drain(&mut transfer, &mut peer, now).unwrap();
    let mut status = reference_position(missing, 0);
    status.push(1);
    assert_eq!(peer.output, packet(6, 2, &status));
}

#[test]
fn malformed_frames_wrong_ack_and_partial_deadlines_fail_closed() {
    let now = Instant::now();
    for broken in [
        vec![0x4e, 0x57, 2, 1, 1, 0, 1, 0, 0, 0, 0],
        vec![0x4e, 0x57, 1, 1, 65, 0, 1, 0, 0, 0],
        packet(4, 1, b"spoofed live"),
        packet(2, 1, &[0; 20]),
    ] {
        let mut transfer = Transfer::default();
        let mut peer = TestPeer::new(Some(id(1)));
        assert!(matches!(
            receive(&mut transfer, &mut peer, now, &broken),
            Err(Error::InvalidFrame)
        ));
        assert_eq!(transfer.peer(), None);
    }
    let mut transfer = Transfer::default();
    let mut peer = TestPeer::new(Some(id(1)));
    receive(&mut transfer, &mut peer, now, &[0x4e]).unwrap();
    assert!(matches!(
        transfer.service_peer(&mut peer, now + Duration::from_secs(3)),
        Err(Error::Timeout)
    ));

    peer.replace(id(2));
    receive(
        &mut transfer,
        &mut peer,
        now,
        &packet(2, 1, &reference_position(CURSOR, 0)),
    )
    .unwrap();
    let demand = transfer.take_history_request().unwrap();
    transfer
        .offer_history(
            demand,
            Record {
                cursor: CURSOR,
                meta: meta(0),
                len: 4,
            },
            b"abcd",
        )
        .unwrap();
    drain(&mut transfer, &mut peer, now).unwrap();
    assert!(matches!(
        receive(
            &mut transfer,
            &mut peer,
            now,
            &packet(3, 1, &reference_position(CURSOR, 3))
        ),
        Err(Error::UnexpectedHistory)
    ));

    peer.replace(id(3));
    transfer.service_peer(&mut peer, now).unwrap();
    transfer.offer_control(id(3), b"partial", now).unwrap();
    peer.credit = 1;
    transfer.service_peer(&mut peer, now).unwrap();
    assert_eq!(peer.output.len(), 1);
    assert!(matches!(
        transfer.service_peer(&mut peer, now + Duration::from_secs(1)),
        Err(Error::Timeout)
    ));
}

#[test]
fn modeled_live_rate_and_expiry_with_bounded_peer_turns() {
    let now = Instant::now();
    let mut transfer = Transfer::default();
    let mut peer = TestPeer::new(Some(id(1)));
    peer.output_limit = 64;
    transfer.service_peer(&mut peer, now).unwrap();
    // An expired, untouched live frame is explicitly reported and discarded.
    transfer
        .offer_live(
            id(1),
            meta(0),
            &[7; 164],
            now + Duration::from_millis(1),
            now,
        )
        .unwrap();
    let loss = transfer
        .service_peer(&mut peer, now + Duration::from_millis(2))
        .unwrap()
        .expired_live
        .unwrap();
    assert_eq!(loss.first_sample, 0);
    assert!(peer.output.is_empty());
    // 1000 blocks, 20 s modeled source timeline. At 64 bytes of progress and
    // one flush per block, the existing owner gets five 2 ms service turns.
    for block in 0..1000u64 {
        let at = now + Duration::from_millis(20 + block * 20);
        let sample = block * 320;
        let pcm = [block as u8; 164];
        transfer
            .offer_live(
                id(1),
                meta(sample),
                &pcm,
                at + Duration::from_millis(50),
                at,
            )
            .unwrap();
        peer.output.clear();
        for turn in 0..5u64 {
            transfer
                .service_peer(&mut peer, at + Duration::from_millis(turn * 2))
                .unwrap();
        }
        let mut body = reference_metadata(sample);
        body.extend_from_slice(&pcm);
        assert_eq!(peer.output, packet(4, 0, &body));
        assert!(!transfer.live_pending());
    }
    let state_bytes = std::mem::size_of::<Transfer>();
    println!("TRANSFER_STATE_BYTES {state_bytes}");
    assert!(state_bytes <= 1024);
}

#[test]
fn pending_tls_flush_retains_frame_and_defers_ack_admission() {
    let now = Instant::now();
    let mut transfer = Transfer::default();
    let mut peer = TestPeer::new(Some(id(1)));
    receive(
        &mut transfer,
        &mut peer,
        now,
        &packet(2, 1, &reference_position(CURSOR, 0)),
    )
    .unwrap();
    let demand = transfer.take_history_request().unwrap();
    transfer
        .offer_history(
            demand,
            Record {
                cursor: CURSOR,
                meta: meta(0),
                len: 200,
            },
            &[1; 200],
        )
        .unwrap();
    // One full write enters TLS, but the provider has not flushed.
    peer.flush_ready = false;
    transfer.service_peer(&mut peer, now).unwrap();
    let sent = peer.output.clone();
    assert_eq!(frames(&sent)[0].0, 5);
    peer.input
        .extend(packet(3, 1, &reference_position(CURSOR, 196)));
    transfer.service_peer(&mut peer, now).unwrap();
    assert!(transfer.take_history_request().is_none());
    assert_eq!(peer.output, sent);
    assert!(!peer.input.is_empty());
    peer.flush_ready = true;
    transfer.service_peer(&mut peer, now).unwrap();
    assert_eq!(peer.output, sent);
    receive(&mut transfer, &mut peer, now, &[]).unwrap();
    assert_eq!(transfer.take_history_request().unwrap().offset, 196);
}

#[test]
fn history_progress_expires_without_storage_or_ack() {
    let now = Instant::now() + Duration::from_secs(1);
    for stage in 0..3 {
        let mut transfer = Transfer::default();
        let mut peer = TestPeer::new(Some(id(1)));
        receive(
            &mut transfer,
            &mut peer,
            now,
            &packet(2, 1, &reference_position(CURSOR, 0)),
        )
        .unwrap();
        let deadline = now + Duration::from_secs(5);
        assert_eq!(transfer.next_deadline(), Some(deadline));
        if stage >= 1 {
            let demand = transfer.take_history_request().unwrap();
            if stage == 2 {
                transfer
                    .offer_history(
                        demand,
                        Record {
                            cursor: CURSOR,
                            meta: meta(0),
                            len: 200,
                        },
                        &[1; 200],
                    )
                    .unwrap();
                drain(&mut transfer, &mut peer, now).unwrap();
            }
        }
        let before = deadline - Duration::from_secs(1);
        // Ordinary control traffic must not extend a stalled history request.
        let controls = receive(&mut transfer, &mut peer, before, &packet(1, 2, b"ready")).unwrap();
        assert_eq!(controls[0].payload(), b"ready");
        assert_eq!(transfer.next_deadline(), Some(deadline));
        assert!(matches!(
            transfer.service_peer(&mut peer, deadline),
            Err(Error::Timeout)
        ));
        assert_eq!(transfer.peer(), None);
        assert_eq!(transfer.next_deadline(), None);
        assert_eq!(peer.retirements, 1);

        // Replacement peer starts from its saved committed cursor/offset.
        peer.replace(id(2));
        receive(
            &mut transfer,
            &mut peer,
            deadline,
            &packet(2, 1, &reference_position(CURSOR, 0)),
        )
        .unwrap();
        let demand = transfer.take_history_request().unwrap();
        transfer
            .offer_history_status(demand, HistoryStatus::Unavailable)
            .unwrap();
        drain(&mut transfer, &mut peer, deadline).unwrap();
        assert_eq!(transfer.next_deadline(), None);
    }
}

#[test]
fn partial_history_cannot_hold_live_and_control_indefinitely() {
    let now = Instant::now() + Duration::from_secs(1);
    for recover in [true, false] {
        let mut transfer = Transfer::default();
        let mut peer = TestPeer::new(Some(id(1)));
        receive(
            &mut transfer,
            &mut peer,
            now,
            &packet(2, 1, &reference_position(CURSOR, 0)),
        )
        .unwrap();
        let demand = transfer.take_history_request().unwrap();
        transfer
            .offer_history(
                demand,
                Record {
                    cursor: CURSOR,
                    meta: meta(0),
                    len: 200,
                },
                &[1; 200],
            )
            .unwrap();
        peer.credit = 1;
        transfer.service_peer(&mut peer, now).unwrap();
        assert_eq!(peer.output.len(), 1);
        let send_deadline = now + Duration::from_millis(100);
        assert_eq!(transfer.next_deadline(), Some(send_deadline));

        transfer.offer_control(id(1), b"reply", now).unwrap();
        let live_deadline = now + Duration::from_millis(30);
        transfer
            .offer_live(id(1), meta(320), &[7; 164], live_deadline, now)
            .unwrap();
        assert_eq!(transfer.next_deadline(), Some(live_deadline));
        let turn = transfer.service_peer(&mut peer, live_deadline).unwrap();
        assert_eq!(turn.expired_live.unwrap().first_sample, 320);
        assert_eq!(transfer.next_deadline(), Some(send_deadline));

        if recover {
            peer.credit = usize::MAX;
            drain(&mut transfer, &mut peer, live_deadline).unwrap();
            assert_eq!(
                frames(&peer.output).iter().map(|v| v.0).collect::<Vec<_>>(),
                [5, 1]
            );
            let ack_at = now + Duration::from_secs(4);
            receive(
                &mut transfer,
                &mut peer,
                ack_at,
                &packet(3, 1, &reference_position(CURSOR, 196)),
            )
            .unwrap();
            assert_eq!(
                transfer.next_deadline(),
                Some(ack_at + Duration::from_secs(5))
            );
            assert_eq!(transfer.take_history_request().unwrap().offset, 196);
        } else {
            assert!(matches!(
                transfer.service_peer(&mut peer, send_deadline),
                Err(Error::Timeout)
            ));
            assert_eq!(transfer.peer(), None);
            assert_eq!(peer.output.len(), 1);
        }
    }
}

#[test]
fn readiness_owner_continues_only_when_the_protocol_advances() {
    let now = Instant::now() + Duration::from_secs(1);
    let mut transfer = Transfer::default();
    let mut peer = TestPeer::new(Some(id(1)));
    peer.input_limit = 3;
    peer.output_limit = 7;
    transfer.service_peer(&mut peer, now).unwrap();

    // One readiness notification, including a buffered command and a pending
    // history request. No other wake is supplied while service makes progress.
    peer.input.extend(packet(1, 1, b"status"));
    peer.input
        .extend(packet(2, 2, &reference_position(CURSOR, 0)));
    let mut turns = 0;
    loop {
        let turn = transfer.service_peer(&mut peer, now).unwrap();
        turns += 1;
        if let Some(control) = turn.control {
            assert_eq!(control.payload(), b"status");
            transfer.offer_control(control.peer, b"ready", now).unwrap();
        }
        if let Some(demand) = transfer.take_history_request() {
            transfer
                .offer_history_status(demand, HistoryStatus::Expired)
                .unwrap();
            transfer
                .offer_live(id(1), meta(0), &[1; 164], now + SEND_TIMEOUT, now)
                .unwrap();
        }
        if !turn.progressed {
            break;
        }
        assert!(turns < 100, "must reach one blocked turn, not spin");
    }
    assert!(peer.input.is_empty());
    assert_eq!(
        frames(&peer.output).iter().map(|v| v.0).collect::<Vec<_>>(),
        [1, 4, 6]
    );
    assert_eq!(transfer.next_deadline(), None);

    // Blocked writes and flushes must return false until actual progress.
    transfer.offer_control(id(1), b"next", now).unwrap();
    peer.credit = 0;
    assert!(!transfer.service_peer(&mut peer, now).unwrap().progressed);
    peer.credit = usize::MAX;
    peer.output_limit = usize::MAX;
    peer.flush_ready = false;
    assert!(transfer.service_peer(&mut peer, now).unwrap().progressed);
    assert!(!transfer.service_peer(&mut peer, now).unwrap().progressed);
    peer.flush_ready = true;
    assert!(transfer.service_peer(&mut peer, now).unwrap().progressed);
    assert!(!transfer.service_peer(&mut peer, now).unwrap().progressed);
}

#[test]
fn accepted_live_frame_releases_plaintext_slot_until_flush() {
    let now = Instant::now();
    let mut transfer = Transfer::default();
    let mut peer = TestPeer::new(Some(id(1)));
    transfer.service_peer(&mut peer, now).unwrap();
    let first_deadline = now + Duration::from_millis(100);
    let second_deadline = now + Duration::from_millis(120);
    transfer
        .offer_live(id(1), meta(0), &[7; 164], first_deadline, now)
        .unwrap();
    peer.flush_ready = false;
    transfer.service_peer(&mut peer, now).unwrap();
    assert!(transfer.live_pending());
    assert_eq!(transfer.next_deadline(), Some(first_deadline));
    transfer
        .offer_live(id(1), meta(320), &[8; 164], second_deadline, now)
        .unwrap();
    assert_eq!(
        transfer.offer_live(id(1), meta(640), &[9; 164], second_deadline, now),
        Err(OfferError::Busy)
    );
    transfer.service_peer(&mut peer, now).unwrap();
    let mut first = reference_metadata(0);
    first.extend_from_slice(&[7; 164]);
    assert_eq!(peer.output, packet(4, 0, &first));
    peer.flush_ready = true;
    drain(&mut transfer, &mut peer, now).unwrap();
    let mut second = reference_metadata(320);
    second.extend_from_slice(&[8; 164]);
    assert_eq!(
        frames(&peer.output),
        [(4, 0, first.as_slice()), (4, 0, second.as_slice())]
    );
    assert!(!transfer.live_pending());
    assert_eq!(transfer.next_deadline(), None);
}

#[test]
fn pending_live_flush_preserves_oldest_deadline_and_newer_loss_identity() {
    let now = Instant::now();
    let mut transfer = Transfer::default();
    let mut peer = TestPeer::new(Some(id(1)));
    transfer.service_peer(&mut peer, now).unwrap();
    peer.flush_ready = false;
    let deadline = now + Duration::from_millis(100);
    transfer
        .offer_live(id(1), meta(0), &[7; 164], deadline, now)
        .unwrap();
    transfer.service_peer(&mut peer, now).unwrap();
    transfer
        .offer_live(
            id(1),
            meta(320),
            &[8; 164],
            now + Duration::from_millis(50),
            now,
        )
        .unwrap();
    let turn = transfer
        .service_peer(&mut peer, now + Duration::from_millis(51))
        .unwrap();
    assert_eq!(turn.expired_live.unwrap().first_sample, 320);
    assert!(transfer.live_pending());
    assert_eq!(transfer.next_deadline(), Some(deadline));
    assert!(matches!(
        transfer.service_peer(&mut peer, deadline),
        Err(Error::Timeout)
    ));
    assert_eq!(peer.retirements, 1);
    assert!(!transfer.live_pending());
    assert_eq!(transfer.next_deadline(), None);
}
