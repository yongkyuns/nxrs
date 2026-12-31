use led::{DeviceError, Led};
use messaging::{bounded, Inbox, Sender};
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
    Timer,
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
    while let Some(event) = wait_event(&inbox, deadline) {
        match event {
            Event::LedChanged(true) => log::info!("LED on"),
            Event::LedChanged(false) => log::info!("LED off"),
            Event::Timer => {
                log::info!("Timer");
                deadline = Instant::now() + HEARTBEAT;
            }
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

fn wait_event(inbox: &Inbox<Event>, deadline: Instant) -> Option<Event> {
    let now = Instant::now();
    if now >= deadline {
        return Some(Event::Timer);
    }
    match inbox.wait(Some(deadline - now)) {
        Ok(event) => Some(event),
        Err(RecvTimeoutError::Timeout) => Some(Event::Timer),
        Err(RecvTimeoutError::Disconnected) => None,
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn overdue_timer_precedes_queued_led_event() {
        let (sender, inbox) = bounded(1);
        assert!(sender.send(Event::LedChanged(true)).is_ok());
        drop(sender);

        assert!(matches!(
            wait_event(&inbox, Instant::now()),
            Some(Event::Timer)
        ));
        let deadline = Instant::now() + Duration::from_secs(10);
        assert!(matches!(
            wait_event(&inbox, deadline),
            Some(Event::LedChanged(true))
        ));
        assert!(wait_event(&inbox, deadline).is_none());
    }

    #[test]
    fn empty_inbox_wakes_on_timer_deadline() {
        let (_sender, inbox) = bounded(1);
        let deadline = Instant::now() + Duration::from_millis(10);
        assert!(matches!(wait_event(&inbox, deadline), Some(Event::Timer)));
        assert!(Instant::now() >= deadline);
    }
}
