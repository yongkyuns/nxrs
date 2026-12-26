//! State decoding and delivery in acquisition task context.
use crate::{Error, Event, State};
use std::io::{self, Read};
use std::sync::atomic::{AtomicBool, Ordering};

// NuttX's button upper half writes a native uint32_t through its buffer.
#[repr(align(4))]
struct Aligned([u8; 4]);

pub(crate) fn collect<R: Read>(
    source: &mut R,
    mask: u32,
    stop: &AtomicBool,
    mut ready: impl FnMut(&R) -> io::Result<bool>,
    mut now: impl FnMut() -> u64,
    sink: &mut impl FnMut(Event) -> messaging::DeliveryResult<Event>,
) -> Result<(), Error> {
    let mut previous = None;
    let mut bytes = Aligned([0; 4]);
    let result = (|| {
        while !stop.load(Ordering::Acquire) {
            if !ready(source).map_err(|_| Error::Io)? {
                break;
            }
            match source.read(&mut bytes.0) {
                Ok(4) => {
                    let pressed = u32::from_ne_bytes(bytes.0) & mask != 0;
                    if previous != Some(pressed) {
                        let state = State {
                            pressed,
                            observed_us: now(),
                        };
                        sink(Event::State(state))
                            .map_err(|rejected| Error::Delivery(rejected.error))?;
                        previous = Some(pressed);
                    }
                }
                Ok(_) => return Err(Error::InvalidReport),
                Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                Err(_) => return Err(Error::Io),
            }
        }
        Ok(())
    })();
    if let Err(error) = result {
        let _ = sink(Event::Fault(error));
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use messaging::{DeliveryError, Rejected};
    use std::io::Cursor;

    #[test]
    fn initial_level_and_changes_ignore_unrelated_or_duplicate_states() {
        let input: Vec<_> = [2u32, 6, 2, 0, 4, 2]
            .into_iter()
            .flat_map(u32::to_ne_bytes)
            .collect();
        let len = input.len();
        let mut source = Cursor::new(input);
        let mut events = Vec::new();
        let mut time = 0;
        collect(
            &mut source,
            2,
            &AtomicBool::new(false),
            |source| Ok(source.position() < len as u64),
            || {
                time += 1;
                time
            },
            &mut |event| {
                events.push(event);
                Ok(())
            },
        )
        .unwrap();
        assert_eq!(
            events,
            [
                Event::State(State {
                    pressed: true,
                    observed_us: 1
                }),
                Event::State(State {
                    pressed: false,
                    observed_us: 2
                }),
                Event::State(State {
                    pressed: true,
                    observed_us: 3
                }),
            ]
        );
    }

    #[test]
    fn delivery_failure_stops_at_first_missing_state_and_remains_an_error() {
        let mut source = Cursor::new(
            [0u32, 1, 0]
                .into_iter()
                .flat_map(u32::to_ne_bytes)
                .collect::<Vec<_>>(),
        );
        let mut observed = 0;
        let result = collect(
            &mut source,
            1,
            &AtomicBool::new(false),
            |_| Ok(true),
            || 10,
            &mut |event| {
                observed += 1;
                match observed {
                    1 => Ok(()),
                    _ => Err(Rejected {
                        value: event,
                        error: DeliveryError::Full,
                    }),
                }
            },
        );
        assert_eq!(result, Err(Error::Delivery(DeliveryError::Full)));
        assert_eq!(source.position(), 8);
        assert_eq!(observed, 3);
    }

    #[test]
    fn malformed_native_record_is_a_fault_and_cancel_skips_read() {
        let mut source = Cursor::new([1, 0]);
        let mut event = None;
        assert_eq!(
            collect(
                &mut source,
                1,
                &AtomicBool::new(false),
                |_| Ok(true),
                || 0,
                &mut |value| {
                    event = Some(value);
                    Ok(())
                }
            ),
            Err(Error::InvalidReport)
        );
        assert_eq!(event, Some(Event::Fault(Error::InvalidReport)));
        assert!(collect(
            &mut source,
            1,
            &AtomicBool::new(true),
            |_| panic!("cancelled"),
            || 0,
            &mut |_| panic!("cancelled")
        )
        .is_ok());
    }
}
