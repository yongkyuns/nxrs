//! Gateway archive entry point. The transport owner supplies an authenticated
//! connection on stdin; the program deliberately has no network listener.
use std::fs::OpenOptions;
use std::io;
use std::path::PathBuf;

fn run() -> io::Result<()> {
    let mut args = std::env::args_os().skip(1);
    let path = PathBuf::from(args.next().ok_or(io::ErrorKind::InvalidInput)?);
    let limit = args
        .next()
        .and_then(|value| value.to_str()?.parse::<u64>().ok())
        .filter(|limit| *limit > 0)
        .ok_or(io::ErrorKind::InvalidInput)?;
    let acknowledged = match args.next().as_deref() {
        None => false,
        Some(arg) if arg == "--acknowledged" => true,
        _ => return Err(io::ErrorKind::InvalidInput.into()),
    };
    if args.next().is_some() {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let mut file = OpenOptions::new().write(true).create_new(true).open(path)?;
    let stats = if acknowledged {
        nxrs_gateway_telemetry::ingest_acknowledged(
            io::stdin().lock(),
            io::stdout().lock(),
            &mut file,
            limit,
        )?
    } else {
        nxrs_gateway_telemetry::ingest(io::stdin().lock(), &mut file, limit)?
    };
    file.sync_all()?;
    eprintln!(
        "protobuf={} syslog={} bytes={} sequence_discontinuities={}",
        stats.protobuf, stats.syslog, stats.bytes, stats.sequence_discontinuities
    );
    Ok(())
}

fn main() {
    if let Err(error) = run() {
        eprintln!(
            "nxrs-gateway-telemetry <new archive path> <byte limit> [--acknowledged]: {error}"
        );
        std::process::exit(1);
    }
}
