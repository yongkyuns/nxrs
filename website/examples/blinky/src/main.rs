use led::{DeviceError, Led};
use messaging::{bounded, Sender};
use std::{
    io::{self, Write},
    process::ExitCode,
    sync::mpsc::RecvTimeoutError,
    thread,
    time::{Duration, Instant},
};

const HALF_PERIOD: Duration = Duration::from_millis(500);
const HEARTBEAT: Duration = Duration::from_secs(1);
const TRANSITIONS: usize = 6;

#[derive(Clone, Copy)]
enum Event {
    LedChanged(bool),
}

fn main() -> ExitCode {
    // Reuse the process-wide logger if a flat NuttX application runs again.
    let _ = logging::install(log::LevelFilter::Info, |_, line| {
        let _ = io::stdout().lock().write_all(line.as_bytes());
    });

    let (events, inbox) = bounded(TRANSITIONS);
    let worker = match thread::Builder::new()
        .stack_size(4096)
        .spawn(move || blink(events))
    {
        Ok(worker) => worker,
        Err(error) => {
            log::error!("Worker start failed: {:?}", error.kind());
            return ExitCode::FAILURE;
        }
    };

    let mut deadline = Instant::now() + HEARTBEAT;
    loop {
        let now = Instant::now();
        if now >= deadline {
            log::info!("Timer");
            deadline = now + HEARTBEAT;
        }
        match inbox.wait(Some(deadline.saturating_duration_since(now))) {
            Ok(Event::LedChanged(true)) => log::info!("LED on"),
            Ok(Event::LedChanged(false)) => log::info!("LED off"),
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => break,
        }
    }

    match worker.join() {
        Ok(Ok(())) => ExitCode::SUCCESS,
        Ok(Err(error)) => {
            log::error!("Error: {error:?}");
            ExitCode::FAILURE
        }
        Err(_) => {
            log::error!("Worker panicked");
            ExitCode::FAILURE
        }
    }
}

fn blink(events: Sender<Event>) -> Result<(), DeviceError> {
    let mut leds = led::open()?;
    leds.supported().validate(0)?;
    let result = blink_sequence(&mut leds, &events);
    if result.is_err() && leds.set(0, false).is_err() {
        log::error!("LED cleanup failed");
    }
    result
}

fn blink_sequence(leds: &mut impl Led, events: &Sender<Event>) -> Result<(), DeviceError> {
    for _ in 0..TRANSITIONS / 2 {
        for on in [true, false] {
            leds.set(0, on)?;
            if events.send(Event::LedChanged(on)).is_err() {
                return leds.set(0, false);
            }
            thread::sleep(HALF_PERIOD);
        }
    }
    Ok(())
}
