//! Navigation report codec and its concrete collector type.
use super::{Snapshot, wire};
use ::telemetry::collector::Report;
use std::io;
use text::Text;

impl Report for Snapshot {
    type Frame = Text<{ wire::CELLULAR_FRAME_BYTES }>;

    fn encode(&self) -> io::Result<Self::Frame> {
        wire::cellular_frame(self)
    }
}

pub type Reports = ::telemetry::collector::Reports<Snapshot>;
