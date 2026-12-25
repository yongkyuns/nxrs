//! Physical qualification fixture. Read both selected IMUs without fusion or BLE.
#![forbid(unsafe_code)]
use imu::{Device, Event, Session, probe::TemperatureReading};
use messaging::{DeliveryError, DeliveryResult, Rejected, Sender};
use std::io::{self, BufWriter, Write};
use std::sync::{
    Arc,
    atomic::{AtomicU32, Ordering},
    mpsc::{RecvTimeoutError, TrySendError},
};
use std::time::{Duration, Instant};

enum Reading {
    Motion(Event),
    Temperature(TemperatureReading),
}

fn deliver(queue: &Sender<(u8, Reading)>, lane: u8, event: Event) -> DeliveryResult<Event> {
    queue
        .try_send((lane, Reading::Motion(event)))
        .map_err(|error| Rejected {
            value: event,
            error: match error {
                TrySendError::Full(_) => DeliveryError::Full,
                TrySendError::Disconnected(_) => DeliveryError::Closed,
            },
        })
}

fn temperature_sink(
    queue: Sender<(u8, Reading)>,
    lane: u8,
    dropped: Arc<AtomicU32>,
) -> impl FnMut(TemperatureReading) {
    move |reading| {
        if queue
            .try_send((lane, Reading::Temperature(reading)))
            .is_err()
        {
            dropped.fetch_add(1, Ordering::Relaxed);
        }
    }
}

fn run() -> Result<(), String> {
    let seconds = std::env::args()
        .nth(1)
        .and_then(|s| s.parse::<u64>().ok())
        .filter(|v| (1..=86_400).contains(v))
        .ok_or("expected duration in seconds")?;
    let first = device::imu();
    let second = device::imu::secondary();
    let first_config = first
        .default_config()
        .map_err(|e| format!("primary: {e:?}"))?;
    let second_config = second
        .default_config()
        .map_err(|e| format!("secondary: {e:?}"))?;
    let (tx, rx) = messaging::bounded(1024);
    let first_tx = tx.clone();
    let second_tx = tx.clone();
    let temperature_dropped = Arc::new(AtomicU32::new(0));
    let (mut one, c1) = first
        .open_with_temperature(
            first_config,
            move |e| deliver(&first_tx, 1, e),
            temperature_sink(tx.clone(), 1, temperature_dropped.clone()),
        )
        .map_err(|e| format!("primary: {e:?}"))?;
    let (mut two, c2) = match second.open_with_temperature(
        second_config,
        move |e| deliver(&second_tx, 2, e),
        temperature_sink(tx, 2, temperature_dropped.clone()),
    ) {
        Ok(opened) => opened,
        Err(e) => {
            let _ = one.request_stop();
            let _ = one.join();
            return Err(format!("secondary: {e:?}"));
        }
    };
    let mut out = BufWriter::with_capacity(4096, io::stdout().lock());
    let begin = Instant::now();
    let end = begin + Duration::from_secs(seconds);
    let mut last_status = begin;
    let mut counts = [0_u64; 2];
    let mut temperatures = [0_u64; 2];
    let mut failure = None;
    let write_result = (|| -> io::Result<()> {
        for (lane, id, c) in [(1, first.id(), c1), (2, second.id(), c2)] {
            writeln!(
                out,
                "ALLAN_CONFIG,{lane},{id},{},{},{},{},{:?}",
                c.rate_millihz,
                c.accel_range_g,
                c.gyro_range_dps,
                c.delivery_interval_us,
                c.counts_scale
            )?;
        }
        writeln!(out, "ALLAN_READY,{seconds}")?;
        out.flush()?;
        while Instant::now() < end {
            match rx.wait(Some(Duration::from_millis(250))) {
                Ok((lane, Reading::Motion(Event::Sample(s)))) => {
                    let [ax, ay, az] = s.accel_mps2.map(f32::to_bits);
                    let [gx, gy, gz] = s.gyro_rps.map(f32::to_bits);
                    writeln!(
                        out,
                        "A,{lane},{:016x},{:016x},{:08x},{},{ax:08x},{ay:08x},{az:08x},{gx:08x},{gy:08x},{gz:08x}",
                        s.sequence,
                        s.timestamp_us,
                        s.sample_interval_us,
                        u8::from(s.is_capture_time)
                    )?;
                    counts[usize::from(lane - 1)] += 1;
                }
                Ok((lane, Reading::Motion(Event::Failed(e)))) => {
                    failure = Some(format!("sensor {lane} failed: {e:?}"));
                    break;
                }
                Ok((lane, Reading::Temperature(reading))) => {
                    let value = match reading.temperature_c {
                        Ok(value) => value,
                        Err(error) => {
                            failure = Some(format!("temperature {lane}: {error:?}"));
                            break;
                        }
                    };
                    writeln!(
                        out,
                        "T,{lane},{:016x},{:08x}",
                        reading.timestamp_us,
                        value.to_bits()
                    )?;
                    temperatures[usize::from(lane - 1)] += 1;
                }
                Err(RecvTimeoutError::Timeout) => {
                    if one.is_finished() || two.is_finished() {
                        failure = Some("sensor worker stopped".into());
                        break;
                    }
                }
                Err(RecvTimeoutError::Disconnected) => {
                    failure = Some("sensors disconnected".into());
                    break;
                }
            }
            if last_status.elapsed() >= Duration::from_secs(30) {
                writeln!(
                    out,
                    "ALLAN_STATUS,{},{},{},{},{}",
                    begin.elapsed().as_secs(),
                    counts[0],
                    counts[1],
                    one.dropped(),
                    two.dropped()
                )?;
                out.flush()?;
                last_status = Instant::now();
            }
        }
        Ok(())
    })();
    let stop1 = one.request_stop();
    let stop2 = two.request_stop();
    let join1 = one.join();
    let join2 = two.join();
    write_result.map_err(|e| format!("console: {e}"))?;
    let lost_temperatures = temperature_dropped.load(Ordering::Relaxed);
    writeln!(
        out,
        "ALLAN_TEMP_END,{},{},{}",
        temperatures[0], temperatures[1], lost_temperatures
    )
    .map_err(|e| e.to_string())?;
    if lost_temperatures != 0 {
        failure = Some(format!("dropped {lost_temperatures} temperature readings"));
    }
    writeln!(
        out,
        "ALLAN_END,{},{},{},{},{},{:?},{:?},{:?},{:?},{:?}",
        begin.elapsed().as_secs(),
        counts[0],
        counts[1],
        one.dropped(),
        two.dropped(),
        stop1,
        stop2,
        join1,
        join2,
        failure
    )
    .map_err(|e| e.to_string())?;
    out.flush().map_err(|e| e.to_string())?;
    if let Some(error) = failure {
        return Err(error);
    }
    stop1
        .and(stop2)
        .and(join1)
        .and(join2)
        .map_err(|e| format!("stop: {e:?}"))?;
    Ok(())
}

fn main() -> std::process::ExitCode {
    match run() {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("ALLAN_ERROR,{error}");
            std::process::ExitCode::FAILURE
        }
    }
}
