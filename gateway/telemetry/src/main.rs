//! Gateway archive entry point. The transport owner supplies an authenticated
//! connection on stdin; optional metrics are available on loopback only.
use nxrs_gateway_telemetry::{
    ingest_acknowledged_observed, ingest_observed,
    metrics::{Metrics, Observer},
};
use std::{fs::OpenOptions, io, path::PathBuf, sync::Arc};

fn run() -> io::Result<()> {
    let mut args = std::env::args_os().skip(1);
    let path = PathBuf::from(args.next().ok_or(io::ErrorKind::InvalidInput)?);
    let limit = args
        .next()
        .and_then(|v| v.to_str()?.parse::<u64>().ok())
        .filter(|limit| *limit > 0)
        .ok_or(io::ErrorKind::InvalidInput)?;
    let mut acknowledged = false;
    let mut metrics_port = None;
    while let Some(arg) = args.next() {
        if arg == "--acknowledged" && !acknowledged {
            acknowledged = true;
        } else if arg == "--metrics-port" && metrics_port.is_none() {
            metrics_port = Some(
                args.next()
                    .and_then(|v| v.to_str()?.parse::<u16>().ok())
                    .filter(|port| *port != 0)
                    .ok_or(io::ErrorKind::InvalidInput)?,
            );
        } else {
            return Err(io::ErrorKind::InvalidInput.into());
        }
    }
    let listener = nxrs_gateway_metrics::bind_optional(metrics_port);
    let mut file = OpenOptions::new().write(true).create_new(true).open(path)?;
    let metrics = listener.as_ref().map(|_| Arc::new(Metrics::default()));
    let mut observer = metrics.clone().map(Observer::new);
    let mut archive = |observer: Option<&mut Observer>| -> io::Result<()> {
        let stats = if acknowledged {
            ingest_acknowledged_observed(
                io::stdin().lock(),
                io::stdout().lock(),
                &mut file,
                limit,
                observer,
            )?
        } else {
            ingest_observed(io::stdin().lock(), &mut file, limit, observer)?
        };
        file.sync_all()?;
        eprintln!(
            "protobuf={} syslog={} bytes={} sequence_discontinuities={}",
            stats.protobuf, stats.syslog, stats.bytes, stats.sequence_discontinuities
        );
        Ok(())
    };
    if let (Some(listener), Some(metrics)) = (listener, metrics) {
        // The synchronous admitted stream can block indefinitely awaiting data.
        // One optional scrape owner makes independent progress and joins at EOF.
        let runtime = match tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
        {
            Ok(runtime) => runtime,
            Err(error) => {
                eprintln!(
                    "nxrs-gateway-telemetry: metrics runtime unavailable: {:?}",
                    error.kind()
                );
                return archive(None);
            }
        };
        let (done, stopped) = tokio::sync::oneshot::channel();
        let worker = match std::thread::Builder::new().name("metrics".into()).spawn(move || {
            runtime.block_on(async {
                tokio::select! {
                    _ = stopped => {},
                    result = nxrs_gateway_metrics::serve(listener, move || metrics.snapshot()) => {
                        if result.is_err() { eprintln!("nxrs-gateway-telemetry: metrics listener stopped"); }
                    }
                }
            });
        }) {
            Ok(worker) => worker,
            Err(error) => { eprintln!("nxrs-gateway-telemetry: metrics worker unavailable: {:?}", error.kind()); return archive(None); }
        };
        let result = archive(observer.as_mut());
        let _ = done.send(());
        if worker.join().is_err() {
            eprintln!("nxrs-gateway-telemetry: metrics worker stopped unexpectedly");
        }
        result
    } else {
        archive(None)
    }
}

fn main() {
    if let Err(error) = run() {
        eprintln!("nxrs-gateway-telemetry <new archive path> <byte limit> [--acknowledged] [--metrics-port PORT]: {error}");
        std::process::exit(1);
    }
}
