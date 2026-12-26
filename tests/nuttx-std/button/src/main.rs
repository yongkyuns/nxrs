//! Firmware link and optional physical initial-state/reopen qualification.
use button::{Device as _, Event, Session as _};
use led::{Device as _, Led as _};
use messaging::{DeliveryError, Rejected};
use std::sync::mpsc::{self, TrySendError};
use std::time::Duration;

fn main() {
    let mut leds = device::led::primary_led().open().expect("open board LEDs");
    leds.set(0, false).unwrap();
    for _ in 0..2 {
        let (tx, rx) = mpsc::sync_channel(4);
        let mut input = device::button::primary_button()
            .open(move |event| {
                tx.try_send(event).map_err(|error| match error {
                    TrySendError::Full(value) => Rejected {
                        value,
                        error: DeliveryError::Full,
                    },
                    TrySendError::Disconnected(value) => Rejected {
                        value,
                        error: DeliveryError::Closed,
                    },
                })
            })
            .expect("open primary button");
        assert!(matches!(button::open(|_| Ok(())), Err(button::Error::Busy)));
        let Event::State(state) = rx
            .recv_timeout(Duration::from_secs(1))
            .expect("initial level")
        else {
            panic!("button fault");
        };
        leds.set(0, state.pressed).unwrap();
        input.request_stop().unwrap();
        input.join().unwrap();
        leds.set(0, false).unwrap();
    }
    println!("PASS: initial state, LED feedback, joined button reopen");
}
