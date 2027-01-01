//! Navigation report codec and its concrete collector type.
use super::{wire, Snapshot};
use ::telemetry::collector::Report;
use std::io;

impl Report for Snapshot {
    type Frame = wire::Frame<{ wire::CELLULAR_FRAME_BYTES }>;

    fn encode(&self) -> io::Result<Self::Frame> {
        wire::cellular_frame(self).map(wire::Frame::Text)
    }
}

/// Collector report queue for navigation snapshots.
pub type Reports = ::telemetry::collector::Reports<Snapshot>;
