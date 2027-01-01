use embedded_hal::i2c::{ErrorKind, ErrorType, I2c, Operation};
use py260::{Error, Py260, Revision, ADDRESS};
use std::{cell::RefCell, rc::Rc};

#[derive(Clone, Debug, PartialEq, Eq)]
enum Event {
    Write(u16, u8),
    Wait(u32),
}

struct Bus {
    revision: Option<Revision>,
    events: Rc<RefCell<Vec<Event>>>,
    fail_register: Option<u16>,
}

impl ErrorType for Bus {
    type Error = ErrorKind;
}

impl I2c for Bus {
    fn transaction(&mut self, address: u8, ops: &mut [Operation<'_>]) -> Result<(), ErrorKind> {
        assert_eq!(address, ADDRESS);
        match ops {
            [Operation::Write(bytes)] => {
                let [hi, lo, value] = *bytes else {
                    panic!("bad register write")
                };
                let reg = u16::from_be_bytes([*hi, *lo]);
                if self.fail_register == Some(reg) {
                    return Err(ErrorKind::Other);
                }
                self.events.borrow_mut().push(Event::Write(reg, *value));
            }
            [Operation::Write(reg), Operation::Read(value)] => {
                value[0] = match (*reg, self.revision) {
                    ([0, 0], Some(Revision::Current)) | ([0], Some(_)) => 0x03,
                    ([0, 1], Some(Revision::Current)) | ([1], Some(_)) => 0x9e,
                    ([2, 0], Some(Revision::Legacy)) => 0xff,
                    ([2, 0], Some(Revision::Current)) => 1,
                    _ => 0,
                };
            }
            _ => panic!("unexpected transaction"),
        }
        Ok(())
    }
}

fn sensor(
    revision: Option<Revision>,
    failure: Option<u16>,
) -> (Py260<Bus>, Rc<RefCell<Vec<Event>>>) {
    let events = Rc::new(RefCell::new(Vec::new()));
    (
        Py260::new(Bus {
            revision,
            events: events.clone(),
            fail_register: failure,
        }),
        events,
    )
}

#[test]
fn both_revisions_configure_jpeg_and_scale_quality() {
    use Event::{Wait, Write};
    for revision in [Revision::Legacy, Revision::Current] {
        let (mut device, events) = sensor(Some(revision), None);
        assert_eq!(device.probe(), Ok(revision));
        device
            .configure_qvga(revision, |ms| {
                events.borrow_mut().push(Wait(ms));
                Ok(())
            })
            .unwrap();
        device.set_jpeg_quality(revision, 81).unwrap();
        let mut expected = vec![Write(0x0102, 0)];
        if revision == Revision::Legacy {
            expected.push(Wait(100));
        }
        expected.extend([
            Write(0x0102, 1),
            Wait(1000),
            Write(0x0120, 1),
            Write(0x0121, 1),
        ]);
        if revision == Revision::Current {
            expected.extend([Write(0x0200, 2), Write(0x0201, 1)]);
        }
        expected.push(Write(
            0x012a,
            if revision == Revision::Legacy { 0 } else { 12 },
        ));
        assert_eq!(*events.borrow(), expected);

        let (mut configured, _) = sensor(Some(revision), None);
        peripheral::camera::Sensor::configure(&mut configured, |_| Ok(())).unwrap();
        assert_eq!(
            peripheral::camera::Sensor::startup_minimum_fps(&configured),
            (revision == Revision::Current).then_some(20)
        );
    }
}

#[test]
fn invalid_sensor_quality_and_bus_failure_stop_before_more_writes() {
    let (mut absent, events) = sensor(None, None);
    assert_eq!(absent.probe(), Err(Error::Unsupported));
    assert_eq!(
        absent.set_jpeg_quality(Revision::Current, 0),
        Err(Error::InvalidQuality)
    );
    assert!(events.borrow().is_empty());

    let (mut device, events) = sensor(Some(Revision::Current), Some(0x0120));
    assert_eq!(
        device.configure_qvga(Revision::Current, |_| Ok(())),
        Err(Error::Bus(ErrorKind::Other))
    );
    assert_eq!(
        *events.borrow(),
        [Event::Write(0x0102, 0), Event::Write(0x0102, 1)]
    );
}
