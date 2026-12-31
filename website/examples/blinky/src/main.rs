use led::{DeviceError, Led};
use messaging::{Sender, bounded};
use std::{
    io::{self, Write},
    process::ExitCode,
    sync::Arc,
    thread,
    time::Duration,
};

const HALF_PERIOD: Duration = Duration::from_millis(500);
const HEARTBEAT: Duration = Duration::from_secs(1);
const TRANSITIONS: usize = 6;
const HEARTBEATS: usize = 2;

#[derive(Clone, Copy)]
enum Event {
    LedChanged(bool),
    Timer,
}

fn main() -> ExitCode {
    // Reuse the process-wide logger if a flat NuttX application runs again.
    let _ = logging::install(log::LevelFilter::Info, |_, line| {
        let _ = io::stdout().lock().write_all(line.as_bytes());
    });

    let leds = match led::open().and_then(|leds| {
        leds.supported().validate(0)?;
        Ok(leds)
    }) {
        Ok(leds) => leds,
        Err(error) => {
            log::error!("Error: {error:?}");
            return ExitCode::FAILURE;
        }
    };
    let (events, inbox) = bounded(TRANSITIONS + HEARTBEATS);
    // The timer will not extend the LED worker's sender lifetime.
    let events = Arc::new(events);
    let timer_events = Arc::downgrade(&events);
    let mut heartbeat = match timer::periodic(HEARTBEAT, move || {
        if let Some(sender) = timer_events.upgrade() {
            // A missed heartbeat may be dropped if the inbox is full.
            let _ = sender.try_send(Event::Timer);
        }
    }) {
        Ok(timer) => timer,
        Err(error) => {
            log::error!("Timer start failed: {:?}", error.kind());
            return ExitCode::FAILURE;
        }
    };
    let worker = match thread::Builder::new()
        .stack_size(4096)
        .spawn(move || blink(leds, &events))
    {
        Ok(worker) => worker,
        Err(error) => {
            log::error!("Worker start failed: {:?}", error.kind());
            return ExitCode::FAILURE;
        }
    };

    let mut heartbeats = 0;
    while let Ok(event) = inbox.wait(None) {
        match event {
            Event::LedChanged(true) => log::info!("LED on"),
            Event::LedChanged(false) => log::info!("LED off"),
            Event::Timer if heartbeats < HEARTBEATS => {
                log::info!("Timer");
                heartbeats += 1;
            }
            Event::Timer => {}
        }
    }

    let timer_ok = match heartbeat.cancel() {
        Ok(()) if heartbeats == HEARTBEATS => true,
        Ok(()) => {
            log::error!("Missing timer notifications");
            false
        }
        Err(error) => {
            log::error!("Timer cancellation failed: {:?}", error.kind());
            false
        }
    };
    match worker.join() {
        Ok(Ok(())) if timer_ok => ExitCode::SUCCESS,
        Ok(Ok(())) => ExitCode::FAILURE,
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

fn blink(mut leds: impl Led, events: &Sender<Event>) -> Result<(), DeviceError> {
    let result = blink_sequence(&mut leds, events);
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
