//! Motion observations and the outputs selected by this application build.
#![forbid(unsafe_code)]

mod clock;
mod communications;
mod diagnostics;
mod error;
mod fusion;
mod health;
mod pairing;
mod preferences;
mod runtime;
mod screen;
mod sensors;
mod tracker;
mod usb;

use logging::log;
use preferences::Interval;
use std::io;

#[derive(Default)]
struct ReportOptions {
    interval: Option<Interval>,
    frames: Option<u32>,
    usb_stream: bool,
}

impl ReportOptions {
    fn parse(&mut self, arg: &str, args: &mut impl Iterator<Item = String>) -> io::Result<bool> {
        match arg {
            "--interval-ms" => {
                self.interval = Some(
                    args.next()
                        .and_then(|value| value.parse().ok())
                        .and_then(Interval::new)
                        .ok_or(io::ErrorKind::InvalidInput)?,
                );
            }
            "--frames" => {
                self.frames = Some(
                    args.next()
                        .and_then(|value| value.parse().ok())
                        .filter(|count| *count > 0)
                        .ok_or(io::ErrorKind::InvalidInput)?,
                );
            }
            "--stream-usb" => self.usb_stream = true,
            _ => return Ok(false),
        }
        Ok(true)
    }
}

fn preferences(requested: Option<Interval>) -> Result<Interval, error::Error> {
    let result = settings::open().and_then(|mut store| match requested {
        Some(interval) => {
            // Only the explicit settings command writes flash.
            if Interval::load(&mut store) != Ok(interval) {
                interval.save(&mut store)?;
            }
            Ok(interval)
        }
        None => Interval::load(&mut store),
    });
    match result {
        Ok(interval) => Ok(interval),
        Err(settings::Error::Unsupported) => Ok(requested.unwrap_or(Interval::DEFAULT)),
        Err(error) if requested.is_none() => {
            log::warn!("motion-tracker settings: {error:?}, using defaults");
            Ok(Interval::DEFAULT)
        }
        Err(error) => Err(error::Error::SettingsSave(error)),
    }
}

pub fn run(args: impl Iterator<Item = String>) -> std::process::ExitCode {
    run_with_pairing_observer(args, |_| {})
}

/// Run with a caller-supplied private pairing presentation endpoint.
/// The normal application never writes pairing credentials to its console or
/// log. An embedding caller may use this callback for its own trusted display.
pub fn run_with_pairing_observer(
    args: impl Iterator<Item = String>,
    observe_pairing: impl FnMut(&[u8; 32]),
) -> std::process::ExitCode {
    // A rejected logger can point at an unknown blocking sink. Do not report
    // its own installation failure through that backend.
    if logging::init(log::LevelFilter::Info).is_err() {
        return std::process::ExitCode::FAILURE;
    }
    match runtime::run(args, observe_pairing) {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(error) => {
            log::error!("motion-tracker: {error}");
            for usage in runtime::USAGE {
                log::info!("{usage}");
            }
            std::process::ExitCode::FAILURE
        }
    }
}
