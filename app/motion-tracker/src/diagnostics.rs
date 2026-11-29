//! Product selection of diagnostic output. The existing communications owner
//! progresses both collector summaries and compact log batches.
use std::{io, time::Instant};
use telemetry::{collector, Snapshot};

#[cfg(not(feature = "compact-logs"))]
mod selected {
    use super::*;
    use std::io::Write;

    pub(crate) fn install() {
        // An embedding host may already have installed a logger.
        let _ = logging::install(log::LevelFilter::Info, |_, line| {
            let _ = io::stderr().lock().write_all(line.as_bytes());
        });
    }

    pub(crate) fn service(
        connection: &mut collector::Upload<'_>,
        reports: &mut collector::Reports,
        now: Instant,
        snapshot: impl FnOnce() -> Snapshot,
    ) -> io::Result<bool> {
        connection.service(reports, now, snapshot)
    }
}

#[cfg(feature = "compact-logs")]
mod selected {
    use super::*;
    use logging::compact;

    pub(crate) fn install() {
        compact::initialize();
    }

    pub(crate) fn service(
        connection: &mut collector::Upload<'_>,
        reports: &mut collector::Reports,
        now: Instant,
        snapshot: impl FnOnce() -> Snapshot,
    ) -> io::Result<bool> {
        connection.service_with_logs(reports, now, snapshot, compact::IDENTITY, || {
            let mut batch = compact::Batch::new();
            compact::try_drain(&mut batch).then_some(batch)
        })
    }
}

pub(super) use selected::{install, service};
