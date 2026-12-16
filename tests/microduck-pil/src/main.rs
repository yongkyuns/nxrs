//! Run the production controller against the qualification mock robot.
#![forbid(unsafe_code)]

#[cfg(feature = "ble-control")]
mod ble_control;

use execution::probe::{self, Heap, Snapshot};
use microduck::CONTROL_HZ;
use microduck_pil::Session;
use std::io::{self, Write};
use std::mem::size_of;
use std::process::ExitCode;
use std::time::{Duration, Instant};

fn heap_report(output: &mut impl Write, phase: &str, arena: &str, heap: &Heap) -> io::Result<()> {
    writeln!(output, "MICRODUCK_HEAP phase={phase} arena={arena} total_bytes={} used_bytes={} free_bytes={} largest_free_block_bytes={} peak_used_bytes={}",
        heap.total_bytes, heap.used_bytes, heap.free_bytes, heap.largest_free_block_bytes, heap.peak_used_bytes)
}

fn resource_report_to(
    output: &mut impl Write,
    phase: &str,
    sample: &Result<Snapshot, execution::Error>,
) -> io::Result<()> {
    match sample {
        Ok(sample) => {
            heap_report(output, phase, "user", &sample.heap)?;
            if let Some(heap) = &sample.kernel_heap {
                heap_report(output, phase, "kernel", heap)?;
            }
            if let Some(stack) = &sample.stack {
                writeln!(
                    output,
                    "MICRODUCK_STACK phase={phase} reserved_bytes={} used_high_water_bytes={}",
                    stack.reserved_bytes, stack.used_high_water_bytes
                )
            } else {
                writeln!(output, "MICRODUCK_STACK phase={phase} status=unavailable")
            }
        }
        Err(error) => writeln!(
            output,
            "MICRODUCK_RESOURCES phase={phase} status=unavailable reason={error:?}"
        ),
    }
}

/// A host child process supplies the same Read/Write contract as the USB console.
/// stderr is reserved for its completed-run report; stdout is protocol only.
struct ProcessStream;

impl std::io::Read for ProcessStream {
    fn read(&mut self, bytes: &mut [u8]) -> io::Result<usize> {
        std::io::Read::read(&mut io::stdin().lock(), bytes)
    }
}

impl Write for ProcessStream {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        io::stdout().lock().write(bytes)
    }

    fn flush(&mut self) -> io::Result<()> {
        io::stdout().lock().flush()
    }
}

fn pil_report(
    output: &mut impl Write,
    session: &Session,
    before: &Result<Snapshot, execution::Error>,
    elapsed: Duration,
) -> io::Result<()> {
    let after = probe::snapshot();
    let m = session.measurements();
    writeln!(output, "MICRODUCK_PIL steps={} duplicates={} rejected={} discarded_bytes={} simulation_s={:.3} wall_s={:.6} control_min_us={} control_mean_us={:.3} control_max_us={} control_overruns={} session_bytes={}",
        m.steps, m.duplicates, m.rejected, m.discarded_bytes, f64::from(m.steps) / f64::from(CONTROL_HZ),
        elapsed.as_secs_f64(), m.control_min.unwrap_or_default().as_micros(),
        m.control_total.as_secs_f64() * 1_000_000.0 / f64::from(m.steps.max(1)),
        m.control_max.as_micros(), m.control_overruns, size_of::<Session>())?;
    resource_report_to(output, "pil_before", before)?;
    resource_report_to(output, "pil_after", &after)?;
    match before
        .as_ref()
        .ok()
        .and_then(|s| s.task_cpu)
        .zip(after.as_ref().ok().and_then(|s| s.task_cpu))
        .and_then(|(a, b)| {
            Some((
                b.run_time.checked_sub(a.run_time)?,
                b.sampled_at.checked_sub(a.sampled_at)?,
            ))
        }) {
        Some((used, window)) if !window.is_zero() => writeln!(
            output,
            "MICRODUCK_CPU task_cpu_us={} window_us={} one_core_pct={:.3}",
            used.as_micros(),
            window.as_micros(),
            100.0 * used.as_secs_f64() / window.as_secs_f64()
        )?,
        _ => writeln!(output, "MICRODUCK_CPU status=unavailable")?,
    }
    resource_report_to(output, "pil_after_report", &probe::snapshot())
}

enum Drive {
    Usb,
    #[cfg(feature = "ble-control")]
    Ble(ble_control::Commands),
}

impl Drive {
    fn cache(&self) -> microduck::WeightCache {
        match self {
            Self::Usb => microduck::WeightCache::Rows48,
            #[cfg(feature = "ble-control")]
            Self::Ble(_) => microduck::WeightCache::Rows4,
        }
    }

    fn velocity(&mut self) -> Option<[f32; 3]> {
        match self {
            Self::Usb => None,
            #[cfg(feature = "ble-control")]
            Self::Ble(commands) => Some(commands.velocity()),
        }
    }

    fn finish(self, _output: &mut impl Write) -> io::Result<()> {
        match self {
            Self::Usb => Ok(()),
            #[cfg(feature = "ble-control")]
            Self::Ble(commands) => commands.finish(_output),
        }
    }
}

fn pil_run(process_stream: bool, mut drive: Drive) -> ExitCode {
    let mut session = Session::default();
    let cached_bytes = if process_stream {
        0
    } else {
        match session.prepare_weight_cache(drive.cache()) {
            Ok(bytes) => bytes,
            Err(error) => {
                eprintln!("MICRODUCK_PIL_INIT_FAIL {error}");
                return ExitCode::FAILURE;
            }
        }
    };
    let before = probe::snapshot();
    let started = Instant::now();
    let result = if process_stream {
        microduck_pil::serve(&mut ProcessStream, &mut session).and_then(|()| {
            pil_report(
                &mut io::stderr().lock(),
                &session,
                &before,
                started.elapsed(),
            )
        })
    } else {
        console::open_binary(Duration::from_secs(1)).and_then(|mut link| {
            // The host waits for this marker after exclusive raw acquisition.
            link.write_all(b"microduck PIL ready\n")?;
            link.flush()?;
            microduck_pil::serve_with_commands(&mut link, &mut session, || drive.velocity())?;
            drive.finish(&mut link)?;
            // STOP has been acknowledged. Keep the bounded nonblocking handle
            // for the report too, so a disconnected reader cannot strand us in
            // the restored console's blocking writes. Faults skip the report.
            writeln!(
                link,
                "MICRODUCK_PLACEMENT internal_weight_bytes={cached_bytes}"
            )?;
            pil_report(&mut link, &session, &before, started.elapsed())
        })
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            // stderr is a separate pipe only for the native test process.
            // A target's fd 2 can still be the blocking USB console even when
            // syslog is routed to RAM. Do not write there after link failure.
            if process_stream {
                eprintln!("MICRODUCK_PIL_FAIL kind={:?}", error.kind());
            }
            ExitCode::FAILURE
        }
    }
}

fn main() -> ExitCode {
    let mut args = std::env::args().skip(1);
    match (args.next().as_deref(), args.next()) {
        (None, None) => pil_run(false, Drive::Usb),
        (Some("--stdio"), None) => pil_run(true, Drive::Usb),
        #[cfg(feature = "ble-control")]
        (Some("--ble"), None) => match ble_control::Commands::start() {
            Ok(commands) => pil_run(false, Drive::Ble(commands)),
            Err(error) => {
                eprintln!("MICRODUCK_BLE_INIT_FAIL {error:?}");
                ExitCode::FAILURE
            }
        },
        _ => {
            eprintln!(
                "usage: microduck-pil [--stdio{}]",
                if cfg!(feature = "ble-control") {
                    " | --ble"
                } else {
                    ""
                }
            );
            ExitCode::FAILURE
        }
    }
}
