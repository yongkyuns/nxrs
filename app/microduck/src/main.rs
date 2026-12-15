//! Run Microduck's trained controller with deterministic inputs on a bare board.
#![forbid(unsafe_code)]

mod profile;

use execution::probe::{self, Heap, Snapshot};
use microduck::{Command, Controller, Sensors, CONTROL_HZ, JOINT_COUNT, MODEL_BYTES, MODEL_MACS};
use profile::{next_release, Timing, PERIOD};
use std::io::{self, Write};
use std::mem::size_of;
use std::process::ExitCode;
use std::time::{Duration, Instant};

const USAGE: &str = "microduck [--steps <positive integer>] [--unpaced]\n\
    Default: 1500 controller updates at 50 Hz (about 30 seconds).\n\
    Inputs are deterministic test data. No motors are connected or commanded.\n\
    --unpaced measures throughput without sleeping; it does not model robot motion.\n\
    microduck --pil        Serve MuJoCo through the profile's binary console.\n\
    microduck --pil-stdio  Serve the same protocol over stdin/stdout for host tests.\n\
    PIL advances simulation time with each request; it does not imply real time.";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Options {
    steps: u32,
    paced: bool,
}

fn options(mut args: impl Iterator<Item = String>) -> Result<Option<Options>, &'static str> {
    let mut value = Options {
        steps: 1500,
        paced: true,
    };
    let mut has_steps = false;
    while let Some(argument) = args.next() {
        match argument.as_str() {
            "--help" if !has_steps && value.paced && args.next().is_none() => return Ok(None),
            "--steps" if !has_steps => {
                value.steps = args
                    .next()
                    .ok_or("missing --steps value")?
                    .parse()
                    .map_err(|_| "--steps must be a positive u32 integer")?;
                if value.steps == 0 {
                    return Err("--steps must be greater than zero");
                }
                has_steps = true;
            }
            "--unpaced" if value.paced => value.paced = false,
            _ => return Err("unknown or repeated option; use --help"),
        }
    }
    Ok(Some(value))
}

/// Repeatable observations independent of produced joint targets. This is input
/// generation for a compute benchmark, not a physics simulation.
fn inputs(step: u32) -> (Sensors, Command) {
    let mut sensors = Sensors::default();
    let mut command = Command::default();
    let phase = (step % 100) as f32 / 50.0;
    let wave = if phase <= 1.0 { phase } else { 2.0 - phase };
    sensors.gyro_rad_s = [0.1 * wave, -0.05 * wave, 0.02 * wave];
    for (index, position) in sensors.joints.position_rad.iter_mut().enumerate() {
        let sign = if index % 2 == 0 { 1.0 } else { -1.0 };
        *position += sign * 0.025 * wave;
        sensors.joints.velocity_rad_s[index] = sign * if phase < 1.0 { 0.025 } else { -0.025 };
    }
    command.velocity = match (step / 250) % 3 {
        0 => [0.0, 0.0, 0.0],
        1 => [0.1, 0.0, 0.0],
        _ => [0.05, 0.02, 0.1],
    };
    (sensors, command)
}

#[derive(Default)]
struct Measurements {
    control: Timing,
    iteration: Timing,
    start_interval: Timing,
    lateness: Timing,
    first_control: Duration,
    deadline_misses: u64,
    skipped_releases: u64,
    work_overruns: u64,
}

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

fn resource_report(phase: &str, sample: &Result<Snapshot, execution::Error>) {
    let _ = resource_report_to(&mut io::stdout().lock(), phase, sample);
}

fn timing_report(name: &str, timing: &Timing) {
    println!(
        "MICRODUCK_TIMING stage={name} samples={} min_us={:.3} mean_us={:.3} max_us={:.3}",
        timing.samples,
        timing.min_us(),
        timing.mean_us(),
        timing.max_us()
    );
}

fn run(options: Options) -> Result<(), &'static str> {
    println!(
        "MICRODUCK_BEGIN input=deterministic actuator_output=none mode={} steps={} requested_hz={CONTROL_HZ}",
        if options.paced { "paced" } else { "unpaced" },
        options.steps
    );
    println!("MICRODUCK_STORAGE model_bytes={MODEL_BYTES} controller_bytes={} timing_bytes={} macs_per_update={MODEL_MACS}",
        size_of::<Controller>(), size_of::<Measurements>());
    println!("MICRODUCK_NOTE timing=wall_clock cpu=separate_probe heap_peak=lifetime stack_peak=lifetime");
    io::stdout().flush().map_err(|_| "cannot flush console")?;
    let mut controller = Controller::new();
    let mut measurements = Measurements::default();
    let before = probe::snapshot();
    let mut checksum = 0.0_f32;
    let mut last_targets = [0.0_f32; JOINT_COUNT];
    let started = Instant::now();
    let mut release = Duration::ZERO;
    let mut previous_start = None;
    for step in 0..options.steps {
        if options.paced {
            std::thread::sleep(release.saturating_sub(started.elapsed()));
        }
        let tick_start = Instant::now();
        if options.paced {
            measurements
                .lateness
                .record(tick_start.duration_since(started).saturating_sub(release));
        }
        if let Some(previous) = previous_start {
            measurements
                .start_interval
                .record(tick_start.duration_since(previous));
        }
        previous_start = Some(tick_start);
        let (sensors, command) = inputs(step);
        let control_start = Instant::now();
        let targets = controller
            .step(&sensors, &command)
            .map_err(|_| "controller rejected benchmark inputs or produced a non-finite result")?;
        let control_time = control_start.elapsed();
        measurements.control.record(control_time);
        if step == 0 {
            measurements.first_control = control_time;
        }
        last_targets = std::hint::black_box(targets.position_rad);
        checksum = checksum * 0.999 + last_targets.iter().sum::<f32>();
        let finished = Instant::now();
        let work = finished.duration_since(tick_start);
        measurements.iteration.record(work);
        measurements.work_overruns += u64::from(work > PERIOD);
        if options.paced {
            let elapsed = finished.duration_since(started);
            measurements.deadline_misses += u64::from(elapsed > release + PERIOD);
            if step + 1 < options.steps {
                let (next, skipped) = next_release(release, elapsed);
                release = next;
                measurements.skipped_releases += skipped;
            }
        }
    }
    let elapsed = started.elapsed();
    let after = probe::snapshot();
    if elapsed.is_zero() {
        return Err("run shorter than clock resolution; request more steps");
    }
    report(
        &measurements,
        &before,
        &after,
        elapsed,
        options.paced,
        checksum,
    );
    println!("MICRODUCK_TARGETS radians={last_targets:?}");
    // Observe the preceding float/array report formatting before using the
    // lifetime high water to size the command's stack reservation.
    resource_report("after_report", &probe::snapshot());
    println!("MICRODUCK_END status=complete");
    Ok(())
}

fn report(
    m: &Measurements,
    before: &Result<Snapshot, execution::Error>,
    after: &Result<Snapshot, execution::Error>,
    elapsed: Duration,
    paced: bool,
    checksum: f32,
) {
    let seconds = elapsed.as_secs_f64();
    let interval_s = m.start_interval.total_seconds();
    let achieved_hz = if interval_s > 0.0 {
        m.start_interval.samples as f64 / interval_s
    } else {
        0.0
    };
    timing_report("controller", &m.control);
    timing_report("iteration", &m.iteration);
    timing_report("start_interval", &m.start_interval);
    if paced {
        timing_report("release_lateness", &m.lateness);
    }
    println!("MICRODUCK_RESULT samples={} elapsed_s={seconds:.6} achieved_hz={achieved_hz:.3} first_control_us={:.3} control_wall_share_pct={:.3} work_overruns={} deadline_misses={} skipped_releases={} checksum={checksum:.6}",
        m.control.samples, m.first_control.as_secs_f64() * 1_000_000.0,
        100.0 * m.control.total_seconds() / seconds,
        m.work_overruns, m.deadline_misses, m.skipped_releases);
    match before
        .as_ref()
        .ok()
        .and_then(|a| a.task_cpu)
        .zip(after.as_ref().ok().and_then(|b| b.task_cpu))
        .and_then(|(a, b)| {
            let used = b.run_time.checked_sub(a.run_time)?;
            let window = b.sampled_at.checked_sub(a.sampled_at)?;
            (!window.is_zero()).then_some((used, window))
        }) {
        Some((cpu, window)) => println!(
            "MICRODUCK_CPU task_cpu_us={} window_us={} one_core_pct={:.3}",
            cpu.as_micros(),
            window.as_micros(),
            100.0 * cpu.as_secs_f64() / window.as_secs_f64()
        ),
        None => println!("MICRODUCK_CPU status=unavailable"),
    }
    resource_report("before", before);
    resource_report("after", after);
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
    session: &microduck::pil::Session,
    before: &Result<Snapshot, execution::Error>,
    elapsed: Duration,
) -> io::Result<()> {
    let after = probe::snapshot();
    let m = session.measurements();
    writeln!(output, "MICRODUCK_PIL steps={} duplicates={} rejected={} discarded_bytes={} simulation_s={:.3} wall_s={:.6} control_min_us={} control_mean_us={:.3} control_max_us={} control_overruns={} session_bytes={}",
        m.steps, m.duplicates, m.rejected, m.discarded_bytes, f64::from(m.steps) / 50.0,
        elapsed.as_secs_f64(), m.control_min.unwrap_or_default().as_micros(),
        m.control_total.as_secs_f64() * 1_000_000.0 / f64::from(m.steps.max(1)),
        m.control_max.as_micros(), m.control_overruns, size_of::<microduck::pil::Session>())?;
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

fn pil_run(process_stream: bool) -> ExitCode {
    use microduck::pil::{self, Session};
    let mut session = Session::default();
    let cached_bytes = if process_stream {
        0
    } else {
        match session.prepare_weights() {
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
        pil::serve(&mut ProcessStream, &mut session).and_then(|()| {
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
            pil::serve(&mut link, &mut session)?;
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
    let args: Vec<_> = std::env::args().skip(1).collect();
    if args.as_slice() == ["--pil"] {
        return pil_run(false);
    }
    if args.as_slice() == ["--pil-stdio"] {
        return pil_run(true);
    }
    match options(args.into_iter()) {
        Ok(None) => {
            println!("{USAGE}");
            ExitCode::SUCCESS
        }
        Ok(Some(options)) => match run(options) {
            Ok(()) => ExitCode::SUCCESS,
            Err(error) => {
                eprintln!("MICRODUCK_FAIL {error}");
                ExitCode::FAILURE
            }
        },
        Err(error) => {
            eprintln!("{error}\n{USAGE}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn invalid_cli_cannot_start_an_empty_or_ambiguous_run() {
        for args in [
            vec!["--steps", "0"],
            vec!["--steps"],
            vec!["--steps", "-1"],
            vec!["--unpaced", "--unpaced"],
            vec!["--help", "extra"],
            vec!["--steps", "1", "--steps", "2"],
        ] {
            assert!(options(args.into_iter().map(String::from)).is_err());
        }
        assert_eq!(
            options(["--unpaced", "--steps", "5"].into_iter().map(String::from)),
            Ok(Some(Options {
                steps: 5,
                paced: false
            }))
        );
    }
}
