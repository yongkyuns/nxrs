//! Navigation report codec and its concrete collector type.
use crate::{wire, Snapshot};
use std::io;
use telemetry::collector::Report;
use text::Text;

pub use telemetry::collector::MAX_REPORT_INTERVAL;
#[cfg(feature = "collector-tls")]
pub use telemetry::collector::{Upload, UploadError};

impl Report for Snapshot {
    type Frame = Text<{ wire::CELLULAR_FRAME_BYTES }>;

    fn encode(&self) -> io::Result<Self::Frame> {
        wire::cellular_frame(self)
    }
}

pub type Reports = telemetry::collector::Reports<Snapshot>;
