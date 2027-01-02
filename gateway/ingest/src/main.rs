#![forbid(unsafe_code)]
use nxrs_camera_ingest::{config::Config, runner, Error, Result};
use std::path::PathBuf;
use tokio::sync::watch;

#[cfg(unix)]
async fn execute() -> Result<()> {
    let mut args=std::env::args_os().skip(1);
    let path=PathBuf::from(args.next().ok_or(Error::Configuration)?);
    let mut require_tls = false;
    let mut check = false;
    let mut update = None;
    let mut maintenance = None;
    use nxrs_camera_ingest::maintenance::Operation;
    let mut initialize = false;
    let mut metrics_port = None;
    while let Some(flag) = args.next() {
        if flag == "--require-camera-tls" && !require_tls { require_tls = true; }
        else if flag == "--check-config" && !check { check = true; }
        else if flag == "--update" && update.is_none() { update = Some(PathBuf::from(args.next().ok_or(Error::Configuration)?)); }
        else if flag == "--maintenance" && maintenance.is_none() {
            maintenance = Some(match args.next().as_deref().and_then(|v| v.to_str()) {
                Some("version") => Operation::Version,
                Some("diagnostics") => Operation::Diagnostics(PathBuf::from(args.next().ok_or(Error::Configuration)?)),
                Some("info") => Operation::Info,
                Some("debug") => Operation::Debug,
                Some("reboot") => Operation::Reboot,
                _ => return Err(Error::Configuration),
            });
        }
        else if flag == "--init-bootstrap" && !initialize { initialize = true; }
        else if flag == "--metrics-port" && metrics_port.is_none() {
            metrics_port = Some(args.next().and_then(|v| v.to_str()?.parse::<u16>().ok()).filter(|p| *p != 0).ok_or(Error::Configuration)?);
        }
        else { return Err(Error::Configuration); }
    }
    if maintenance.is_some() && (update.is_some() || initialize || check || metrics_port.is_some()) { return Err(Error::Configuration); }
    let config=Config::load(&path)?;
    if metrics_port.is_some() && (initialize || check || update.is_some()) { return Err(Error::Configuration); }
    if initialize {
        if check || update.is_some() { return Err(Error::Configuration); }
        return nxrs_camera_ingest::bootstrap::initialize(&config);
    }
    if require_tls && config.camera_tls.is_none() && config.bootstrap.is_none() { return Err(Error::Configuration); }
    if check && update.is_some() { return Err(Error::Configuration); }
    if check { return nxrs_camera_ingest::check(&config); }
    if config.bootstrap.is_none() {
      if let Some(operation) = maintenance.as_ref() {
        return nxrs_camera_ingest::maintenance::execute(&config, operation).await;
      }
      if let Some(image) = update.take() {
        nxrs_camera_ingest::update::upload(&config, &image).await?;
        println!("Firmware received; installation and trial confirmation are pending.");
        return Ok(());
      }
    }
    let listener = nxrs_gateway_metrics::bind_optional(metrics_port);
    let metrics = listener.as_ref().map(|_| std::sync::Arc::new(nxrs_camera_ingest::metrics::Metrics::default()));
    let scrape = if let (Some(listener), Some(metrics)) = (listener, metrics.clone()) {
        Some(tokio::spawn(async move {
            if nxrs_gateway_metrics::serve(listener, move || metrics.snapshot()).await.is_err() {
                eprintln!("nxrs-camera-ingest: metrics listener stopped");
            }
        }))
    } else { None };
    let mut term=tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())?;
    let (stop,rx)=watch::channel(false);
    let signal=tokio::spawn(async move {
        tokio::select! { _=tokio::signal::ctrl_c()=>{}, _=term.recv()=>{} }
        let _=stop.send(true);
    });
    let result=if config.bootstrap.is_some() {
        if let Some(operation)=maintenance { nxrs_camera_ingest::bootstrap::maintenance(config,operation,rx).await }
        else if let Some(image)=update { nxrs_camera_ingest::bootstrap::update(config,image,rx).await }
        else { nxrs_camera_ingest::bootstrap::run_with_metrics(config,rx,metrics).await }
    } else { runner::run_with_metrics(config,rx,metrics).await };
    signal.abort(); let _=signal.await;
    if let Some(task) = scrape { task.abort(); let _ = task.await; }
    result
}
#[cfg(not(unix))]
async fn execute() -> Result<()> { Err(Error::Configuration) }
fn main() {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .max_blocking_threads(1)
        .enable_all()
        .build()
        .expect("camera ingest runtime");
    if let Err(category)=runtime.block_on(execute()) {
        eprintln!("nxrs-camera-ingest: {category}");
        std::process::exit(1);
    }
}
