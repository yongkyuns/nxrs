use super::ffi::Peer;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, Instant};

static ACKS_RECEIVED: AtomicU32 = AtomicU32::new(0);

pub(super) fn ack_received() {
    ACKS_RECEIVED.fetch_add(1, Ordering::Relaxed);
}

#[derive(Clone, Copy, Debug, Default)]
pub(super) struct Report {
    enqueued: usize,
    acknowledged: usize,
    notified: usize,
    retransmitted: usize,
    full_writes: usize,
    native_blocked: usize,
    block_reason: [usize; 4],
    ack_rx: u32,
    peak_queued: usize,
    queued: usize,
    unacknowledged: usize,
    repairing: bool,
    max_service_gap_us: u128,
}

pub(super) struct Tx {
    interval_start: Option<Instant>,
    last_service: Option<Instant>,
    report: Report,
}

impl Tx {
    pub(super) const fn new() -> Self {
        Self {
            interval_start: None,
            last_service: None,
            report: Report {
                enqueued: 0,
                acknowledged: 0,
                notified: 0,
                retransmitted: 0,
                full_writes: 0,
                native_blocked: 0,
                block_reason: [0; 4],
                ack_rx: 0,
                peak_queued: 0,
                queued: 0,
                unacknowledged: 0,
                repairing: false,
                max_service_gap_us: 0,
            },
        }
    }

    pub(super) fn enqueued(&mut self, count: usize, queued: usize) {
        self.report.enqueued += count;
        self.report.full_writes += usize::from(count == 0);
        self.report.peak_queued = self.report.peak_queued.max(queued);
    }

    pub(super) fn acknowledged(&mut self, count: usize) {
        self.report.acknowledged += count;
    }

    pub(super) fn notified(&mut self, count: usize, repair: bool, blocked: u8) {
        self.report.notified += count;
        self.report.native_blocked += usize::from(count == 0);
        if count == 0 {
            self.report.block_reason[usize::from(blocked)] += 1;
        }
        if repair {
            self.report.retransmitted += count;
        }
    }

    pub(super) fn snapshot(
        &mut self,
        now: Instant,
        queued: usize,
        unacknowledged: usize,
        repairing: bool,
    ) -> Option<Report> {
        if let Some(last) = self.last_service.replace(now) {
            self.report.max_service_gap_us = self
                .report
                .max_service_gap_us
                .max(now.duration_since(last).as_micros());
        }
        let started = self.interval_start.get_or_insert(now);
        if now.duration_since(*started) < Duration::from_secs(1) {
            return None;
        }
        *started = now;
        self.report.ack_rx = ACKS_RECEIVED.swap(0, Ordering::Relaxed);
        self.report.queued = queued;
        self.report.unacknowledged = unacknowledged;
        self.report.repairing = repairing;
        Some(std::mem::take(&mut self.report))
    }
}

pub(super) fn report(report: Option<Report>, peer: &Peer) {
    if let Some(report) = report {
        log::info!(
            "BLE TX: enqueued: {}, acknowledged: {}, notified: {}, retransmitted: {}, full_writes: {}, native_blocked: {}, peak: {}, queued: {}, sent: {}, repair: {}, acks: {}, gap_us: {}",
            report.enqueued,
            report.acknowledged,
            report.notified,
            report.retransmitted,
            report.full_writes,
            report.native_blocked,
            report.peak_queued,
            report.queued,
            report.unacknowledged,
            u8::from(report.repairing),
            report.ack_rx,
            report.max_service_gap_us,
        );
        if report.native_blocked != 0 || (report.unacknowledged != 0 && report.acknowledged < 5_000)
        {
            let [iob, credits, queued, pending, total] = peer.pressure();
            log::info!(
                "BLE pressure: qfull={} iob_block={} meta={} iob_free={iob} credits={credits} queue={queued} pending={pending}/{total}",
                report.block_reason[1],
                report.block_reason[2],
                report.block_reason[3]
            );
        }
    }
}

pub(super) fn interval(units: u16) {
    log::info!("BLE interval: units={units}");
}

pub(super) fn interval_request(status: i32) {
    log::info!("BLE interval request: status={status}");
}

pub(super) fn timed_out(peer: &Peer, queued: usize, sent: usize) {
    let [iob, credits, queued_acl, pending, total] = peer.pressure();
    log::warn!("BLE notification progress timed out: queued={queued} sent={sent} iob={iob} credits={credits} acl_queued={queued_acl} acl_pending={pending}/{total}");
}
