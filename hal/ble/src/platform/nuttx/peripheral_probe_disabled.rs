use super::ffi::Peer;
use std::time::Instant;

pub(super) fn ack_received() {}

pub(super) struct Report;
pub(super) struct Tx;
impl Tx {
    pub(super) const fn new() -> Self {
        Self
    }
    pub(super) fn enqueued(&mut self, _: usize, _: usize) {}
    pub(super) fn acknowledged(&mut self, _: usize) {}
    pub(super) fn notified(&mut self, _: usize, _: bool, _: u8) {}
    pub(super) fn snapshot(&mut self, _: Instant, _: usize, _: usize, _: bool) -> Option<Report> {
        None
    }
}
pub(super) fn report(_: Option<Report>, _: &Peer) {}

pub(super) fn interval(_: u16) {}
pub(super) fn interval_request(_: i32) {}

pub(super) fn timed_out(_: &Peer, _: usize, _: usize) {}
