use led::{DeviceError, Led};
use messaging::{bounded, Sender};
use os::timer::PeriodicTimer;
use std::{
    io::{self, Write},
    process::ExitCode,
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
    let timer = match PeriodicTimer::start(HEARTBEAT) {
        Ok(timer) => timer,
        Err(error) => {
            log::error!("Timer start failed: {:?}", error.kind());
            return ExitCode::FAILURE;
        }
    };

    let (events, inbox) = bounded(TRANSITIONS + HEARTBEATS);
    let timer_events = events.clone();
    let ticker = match thread::Builder::new()
        .stack_size(4096)
        .spawn(move || heartbeat(timer, timer_events))
    {
        Ok(ticker) => ticker,
        Err(error) => {
            log::error!("Timer worker start failed: {:?}", error.kind());
            return ExitCode::FAILURE;
        }
    };
    let worker = match thread::Builder::new()
        .stack_size(4096)
        .spawn(move || blink(leds, events))
    {
        Ok(worker) => worker,
        Err(error) => {
            drop(inbox);
            let _ = ticker.join();
            log::error!("LED worker start failed: {:?}", error.kind());
            return ExitCode::FAILURE;
        }
    };

    while let Ok(event) = inbox.wait(None) {
        match event {
            Event::LedChanged(true) => log::info!("LED on"),
            Event::LedChanged(false) => log::info!("LED off"),
            Event::Timer => log::info!("Timer"),
        }
    }

    let led_ok = match worker.join() {
        Ok(Ok(())) => true,
        Ok(Err(error)) => {
            log::error!("Error: {error:?}");
            false
        }
        Err(_) => {
            log::error!("LED worker panicked");
            false
        }
    };
    let timer_ok = match ticker.join() {
        Ok(Ok(())) => true,
        Ok(Err(error)) => {
            log::error!("Timer failed: {:?}", error.kind());
            false
        }
        Err(_) => {
            log::error!("Timer worker panicked");
            false
        }
    };
    if led_ok && timer_ok {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}

fn heartbeat(mut timer: PeriodicTimer, events: Sender<Event>) -> io::Result<()> {
    for _ in 0..HEARTBEATS {
        timer.wait()?;
        if events.send(Event::Timer).is_err() {
            break;
        }
    }
    Ok(())
}

fn blink(mut leds: impl Led, events: Sender<Event>) -> Result<(), DeviceError> {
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
    fn native_timer_producer_delivers_events_and_closes_inbox() {
        let (sender, inbox) = bounded(HEARTBEATS);
        let timer = PeriodicTimer::start(Duration::from_millis(10)).unwrap();
        let worker = thread::spawn(move || heartbeat(timer, sender));
        for _ in 0..HEARTBEATS {
            assert!(matches!(inbox.wait(None), Ok(Event::Timer)));
        }
        assert!(inbox.wait(None).is_err());
        assert!(worker.join().unwrap().is_ok());
    }
}
