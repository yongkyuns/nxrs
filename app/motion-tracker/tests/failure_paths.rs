//! Isolated host witness: error propagation is independent of heap allocation.
//! Setup, output, arbitrary custom formatters, and native TLS/runtime allocation
//! are excluded. No logger is installed in the measured watchdog scenarios.
#![forbid(unsafe_code)]

#[allow(dead_code)]
#[path = "../src/error.rs"]
mod error;

#[path = "../src/communications/identity.rs"]
mod identity;

mod health {
    // Exercise the production supervision flow with the existing watchdog traits.
    // No device is opened and the fixture adds no production test hook.
    #[allow(dead_code)]
    mod production {
        include!("../src/health.rs");

        use std::cell::Cell;

        #[derive(Default)]
        struct Calls {
            fed: Cell<usize>,
            disarmed: Cell<usize>,
            dropped: Cell<usize>,
        }

        struct Timer<'a> {
            calls: &'a Calls,
            feed: Result<(), DeviceError>,
            disarm: Result<(), DeviceError>,
        }

        impl watchdog::ArmedWatchdog for Timer<'_> {
            fn disarm(&mut self) -> Result<(), DeviceError> {
                self.calls.disarmed.set(self.calls.disarmed.get() + 1);
                self.disarm
            }
        }

        impl RuntimeWatchdog for Timer<'_> {
            fn feed(&mut self) -> Result<(), DeviceError> {
                self.calls.fed.set(self.calls.fed.get() + 1);
                self.feed
            }
        }

        impl Drop for Timer<'_> {
            fn drop(&mut self) {
                self.calls.dropped.set(self.calls.dropped.get() + 1);
            }
        }

        pub(super) fn scenarios() {
            let result = supervise(Err::<Timer<'_>, _>(DeviceError::Busy), |_, _| {
                panic!("a failed watchdog arm must not start the workload")
            });
            assert!(matches!(result, Err(Error::WatchdogArm(DeviceError::Busy))));

            let mut ran = false;
            supervise(
                Err::<Timer<'_>, _>(DeviceError::Unsupported),
                |mut timer, _| {
                    ran = true;
                    assert!(timer.is_none());
                    progress(&mut timer)
                },
            )
            .unwrap();
            assert!(ran);

            for feed in [Ok(()), Err(DeviceError::Io)] {
                for disarm in [Ok(()), Err(DeviceError::InvalidState)] {
                    let calls = Calls::default();
                    let timer = Timer {
                        calls: &calls,
                        feed,
                        disarm,
                    };
                    let result = supervise(Ok(timer), |mut timer, _| progress(&mut timer));
                    match (feed, disarm, result) {
                        (Err(cause), _, Err(Error::WatchdogFeed(actual))) => {
                            assert_eq!(actual, cause);
                        }
                        (Ok(()), Err(cause), Err(Error::WatchdogDisarm(actual))) => {
                            assert_eq!(actual, cause);
                        }
                        (Ok(()), Ok(()), Ok(())) => {}
                        other => panic!("unexpected supervision result: {other:?}"),
                    }
                    assert_eq!(calls.fed.get(), 1);
                    assert_eq!(calls.disarmed.get(), 1);
                    assert_eq!(calls.dropped.get(), 1);
                }
            }

            // Primary work errors survive failed disarm and nonquiescent shutdown.
            for quiescent in [true, false] {
                let calls = Calls::default();
                let timer = Timer {
                    calls: &calls,
                    feed: Ok(()),
                    disarm: Err(DeviceError::Io),
                };
                let result = supervise(Ok(timer), |_, quiet| {
                    *quiet = quiescent;
                    Err(std::io::Error::from_raw_os_error(28).into())
                });
                let Err(Error::Io(error)) = result else {
                    panic!("cleanup must preserve the primary I/O error");
                };
                assert_eq!(error.raw_os_error(), Some(28));
                assert_eq!(calls.disarmed.get(), usize::from(quiescent));
                assert_eq!(calls.dropped.get(), 1);
            }

            let calls = Calls::default();
            let timer = Timer {
                calls: &calls,
                feed: Ok(()),
                disarm: Ok(()),
            };
            let result = supervise(Ok(timer), |_, quiet| {
                *quiet = false;
                Ok(())
            });
            assert!(matches!(result, Err(Error::ShutdownIncomplete)));
            assert_eq!(calls.disarmed.get(), 0);
            assert_eq!(calls.dropped.get(), 1);
        }
    }

    pub(crate) fn scenarios() {
        production::scenarios();
    }
}

use error::{CommunicationsError, Error};
use navigation::observations::SensorFault;
use nxrs_allocation_probe::{begin_measurement, Tracking};
use std::alloc::System;
use std::error::Error as _;
use std::fmt::{self, Write as _};
use std::io::{self, Write};
use std::time::{Duration, Instant};
use telemetry::collector::{Reports, UploadError};
use text::Text;

#[global_allocator]
static ALLOCATOR: Tracking<System> = Tracking::new(System);

fn measured<T>(case: &str, action: impl FnOnce() -> T) -> T {
    let before = ALLOCATOR.snapshot();
    let value = action();
    let after = ALLOCATOR.snapshot();
    after.no_allocator_calls_since(before).unwrap();
    after.report(before, "motion-tracker", case, "fault-propagation");
    value
}

fn bounded_errors() {
    let faults = [
        (
            Error::WatchdogArm(watchdog::DeviceError::Busy),
            "arm tracker watchdog: Busy",
        ),
        (
            Error::WatchdogFeed(watchdog::DeviceError::Io),
            "feed tracker watchdog: Io",
        ),
        (
            Error::WatchdogDisarm(watchdog::DeviceError::InvalidState),
            "disarm tracker watchdog: InvalidState",
        ),
        (Error::ShutdownIncomplete, "tracker shutdown incomplete"),
        (
            Error::SensorStart(SensorFault::Imu(0, imu::DeviceError::Io)),
            "open required sensor: Imu(0, Io)",
        ),
        (
            Error::SensorStop(SensorFault::Gnss(gnss::DeviceError::Io)),
            "stop sensor acquisition: Gnss(Io)",
        ),
        (
            Error::SensorsUnavailable,
            "sensor acquisition failed or an IMU never reported",
        ),
        (Error::InboxClosed, "tracker event inbox closed"),
        (
            Error::ClockStop(time::Error::Io),
            "stop clock correction: Io",
        ),
        (
            Error::ClockStop(time::Error::Unsupported),
            "stop clock correction: Unsupported",
        ),
        (Error::TouchStop(touch::Error::Io), "stop touch: Io"),
        (Error::TouchJoin(touch::Error::Busy), "join touch: Busy"),
    ];
    for (error, expected) in faults {
        let mut output = Text::<128>::new();
        write!(output, "{error}").unwrap();
        assert_eq!(output.bytes(), expected.as_bytes());
        let mut full = Text::<1>::new();
        assert!(write!(full, "{error}").is_err());
    }

    for cause in [
        tls::Error::Unsupported,
        tls::Error::Busy,
        tls::Error::Entropy,
        tls::Error::Poisoned,
        tls::Error::InvalidInput,
        tls::Error::Capacity,
        tls::Error::Crypto,
        tls::Error::Authentication,
        tls::Error::Time,
        tls::Error::Io,
    ] {
        let error = UploadError::from(cause);
        let UploadError::Tls(actual) = &error else {
            unreachable!()
        };
        assert_eq!(*actual, cause);
        let mut output = Text::<128>::new();
        write!(output, "{error}").unwrap();
        if cause == tls::Error::Authentication {
            // The independent TLS rejection fixture observes this diagnostic.
            assert_eq!(output.bytes(), b"collector TLS: Authentication");
        }
        let mut full = Text::<1>::new();
        assert!(write!(full, "{error}").is_err());
    }
}

fn settings_errors() {
    for (cause, expected) in [
        (
            settings::Error::Unsupported,
            "save tracker settings: Unsupported",
        ),
        (
            settings::Error::InvalidInput,
            "save tracker settings: InvalidInput",
        ),
        (
            settings::Error::BufferTooSmall,
            "save tracker settings: BufferTooSmall",
        ),
        (settings::Error::Full, "save tracker settings: Full"),
        (settings::Error::Io, "save tracker settings: Io"),
    ] {
        let error = Error::SettingsSave(cause);
        let Error::SettingsSave(actual) = &error else {
            unreachable!()
        };
        assert_eq!(*actual, cause);
        // The HAL cause remains typed; it does not implement std::error::Error.
        assert!(error.source().is_none());
        let mut output = Text::<128>::new();
        write!(output, "{error}").unwrap();
        assert_eq!(output.bytes(), expected.as_bytes());
        let mut full = Text::<1>::new();
        assert!(write!(full, "{error}").is_err());
    }
    // Adding a settings-specific variant must preserve the existing I/O source.
    let original = io::Error::from_raw_os_error(28);
    let error = Error::from(original);
    let source = error.source().unwrap().downcast_ref::<io::Error>().unwrap();
    assert_eq!(source.raw_os_error(), Some(28));
}

fn communications_errors() {
    for (error, expected) in [
        (
            CommunicationsError::ReaderInUse,
            "communications reader is in use",
        ),
        (
            CommunicationsError::Panicked,
            "telemetry links task panicked",
        ),
        (
            CommunicationsError::Priority(execution::Error::Io),
            "telemetry links priority: Io",
        ),
        (
            CommunicationsError::InvalidInterval("telemetry report interval"),
            "telemetry report interval must be greater than zero and at most one day",
        ),
        (
            CommunicationsError::TlsUnavailable("collector"),
            "collector TLS is unavailable",
        ),
        (
            CommunicationsError::Cellular(cellular::Error::RecoveryRequired),
            "the modem did not return to command mode",
        ),
        (
            CommunicationsError::Pairing(telemetry::radio::PairingError::Ble(ble::Error::Busy)),
            "BLE: Busy",
        ),
        (
            CommunicationsError::Pairing(telemetry::radio::PairingError::Tls(tls::Error::Entropy)),
            "Pairing key: Entropy",
        ),
    ] {
        let mut output = Text::<128>::new();
        write!(output, "{error}").unwrap();
        assert_eq!(output.bytes(), expected.as_bytes());
    }
}

fn identity_retry() {
    for cause in [
        tls::Error::Unsupported,
        tls::Error::Busy,
        tls::Error::Entropy,
        tls::Error::Poisoned,
        tls::Error::InvalidInput,
        tls::Error::Capacity,
        tls::Error::Crypto,
        tls::Error::Authentication,
        tls::Error::Time,
        tls::Error::Io,
    ] {
        let slot = std::cell::OnceCell::new();
        let mut attempts = 0;
        for expected in 1..=2 {
            let result = identity::get(&slot, 3, || {
                attempts += 1;
                Err(cause)
            });
            let error = CommunicationsError::from(result.err().unwrap());
            let CommunicationsError::Tls(actual) = error else {
                panic!("identity failure lost its TLS cause");
            };
            assert_eq!(actual, cause);
            assert_eq!(attempts, expected);
            assert!(
                slot.get().is_none(),
                "failed identity must remain retryable"
            );
            let mut output = Text::<128>::new();
            write!(output, "{error}").unwrap();
            assert!(output.bytes().starts_with(b"TLS: "));
        }
    }
}

fn navigation_errors() {
    use io::ErrorKind;
    use navigation::SensorError;
    for (cause, expected) in [
        (imu::DeviceError::Unsupported, ErrorKind::Unsupported),
        (imu::DeviceError::Busy, ErrorKind::WouldBlock),
        (imu::DeviceError::Full, ErrorKind::WouldBlock),
        (imu::DeviceError::Timeout, ErrorKind::TimedOut),
        (imu::DeviceError::Io, ErrorKind::Other),
        (imu::DeviceError::InvalidData, ErrorKind::InvalidData),
    ] {
        let error = SensorError::Imu(cause);
        assert_eq!(error.kind(), expected);
        let SensorError::Imu(actual) = &error else {
            unreachable!()
        };
        assert_eq!(*actual, cause);
        let mut output = Text::<128>::new();
        write!(output, "{error}").unwrap();
    }
    for (cause, expected) in [
        (gnss::DeviceError::Unsupported, ErrorKind::Unsupported),
        (gnss::DeviceError::Busy, ErrorKind::WouldBlock),
        (gnss::DeviceError::Full, ErrorKind::WouldBlock),
        (gnss::DeviceError::Timeout, ErrorKind::TimedOut),
        (gnss::DeviceError::Io, ErrorKind::Other),
        (gnss::DeviceError::InvalidData, ErrorKind::InvalidData),
    ] {
        let error = SensorError::Gnss(cause);
        assert_eq!(error.kind(), expected);
        let SensorError::Gnss(actual) = &error else {
            unreachable!()
        };
        assert_eq!(*actual, cause);
        let mut output = Text::<128>::new();
        write!(output, "{error}").unwrap();
    }
    let error = SensorError::from(io::Error::from_raw_os_error(28));
    let source = error.source().unwrap().downcast_ref::<io::Error>().unwrap();
    assert_eq!(source.raw_os_error(), Some(28));
}

#[derive(Debug)]
struct Original {
    tag: u32,
}
impl fmt::Display for Original {
    fn fmt(&self, output: &mut fmt::Formatter<'_>) -> fmt::Result {
        output.write_str("original transport cause")
    }
}
impl std::error::Error for Original {}

fn retained_sources() {
    for repeated in [false, true] {
        // This original error owns an allocation before the propagation window.
        let original = io::Error::other(Original { tag: 0x1357_9bdf });
        let address = original
            .get_ref()
            .unwrap()
            .downcast_ref::<Original>()
            .unwrap() as *const _;
        let error = measured(
            if repeated {
                "io-source-repeat"
            } else {
                "io-source-first"
            },
            || {
                let error = Error::CommunicationsStop(CommunicationsError::Io(original));
                let source = error
                    .source()
                    .unwrap()
                    .source()
                    .unwrap()
                    .downcast_ref::<io::Error>()
                    .unwrap();
                let actual = source
                    .get_ref()
                    .unwrap()
                    .downcast_ref::<Original>()
                    .unwrap();
                assert_eq!(actual.tag, 0x1357_9bdf);
                assert!(std::ptr::eq(address, actual));
                let mut output = Text::<128>::new();
                write!(output, "{error}").unwrap();
                assert_eq!(
                    output.bytes(),
                    b"stop communications: original transport cause"
                );
                error
            },
        );
        // Destruction frees the original, preexisting error outside the window.
        drop(error);

        let original = io::Error::other(Original { tag: 0x2468_ace0 });
        let address = original
            .get_ref()
            .unwrap()
            .downcast_ref::<Original>()
            .unwrap() as *const _;
        let error = measured(
            if repeated {
                "tls-source-repeat"
            } else {
                "tls-source-first"
            },
            || {
                let error = UploadError::from(original);
                let source = error.source().unwrap().downcast_ref::<io::Error>().unwrap();
                let actual = source
                    .get_ref()
                    .unwrap()
                    .downcast_ref::<Original>()
                    .unwrap();
                assert_eq!(actual.tag, 0x2468_ace0);
                assert!(std::ptr::eq(address, actual));
                let mut output = Text::<128>::new();
                write!(output, "{error}").unwrap();
                assert_eq!(output.bytes(), b"original transport cause");
                error
            },
        );
        drop(error);
    }
}

struct Broken {
    prefix: [u8; 7],
    wrote: bool,
}
impl Write for Broken {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if self.wrote {
            return Err(io::Error::from_raw_os_error(104));
        }
        self.prefix.copy_from_slice(&bytes[..7]);
        self.wrote = true;
        Ok(7)
    }
    fn flush(&mut self) -> io::Result<()> {
        panic!("an incomplete failed frame must not flush")
    }
}

struct Reconnected {
    bytes: [u8; telemetry::wire::CELLULAR_FRAME_BYTES],
    len: usize,
}
impl Write for Reconnected {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.bytes[self.len..self.len + bytes.len()].copy_from_slice(bytes);
        self.len += bytes.len();
        Ok(bytes.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

fn collector_recovery() {
    let now = Instant::now();
    let interval = Duration::from_secs(60);
    let mut reports = Reports::new(interval, now).unwrap();
    let sample = telemetry::Snapshot::from(navigation::observations::Snapshot::<1> {
        imu: [telemetry::Reading::Waiting],
        gnss: None,
    });
    let expected = telemetry::wire::cellular_frame(&sample).unwrap();
    let mut broken = Broken {
        prefix: [0; 7],
        wrote: false,
    };
    assert!(!reports.service(&mut broken, now, || sample).unwrap());
    let error = reports
        .service(&mut broken, now, || {
            panic!("a partial frame must not resample")
        })
        .map_err(UploadError::Io)
        .unwrap_err();
    let UploadError::Io(source) = error else {
        unreachable!()
    };
    assert_eq!(source.raw_os_error(), Some(104));
    assert_eq!(broken.prefix, expected.bytes()[..7]);

    reports.reset_stream();
    let mut replacement = Reconnected {
        bytes: [0; telemetry::wire::CELLULAR_FRAME_BYTES],
        len: 0,
    };
    assert!(!reports
        .service(&mut replacement, now, || panic!(
            "retry must retain the spent interval"
        ))
        .unwrap());
    assert_eq!(replacement.len, 0);
    assert!(reports
        .service(&mut replacement, now + interval, || sample)
        .unwrap());
    assert_eq!(&replacement.bytes[..replacement.len], expected.bytes());
}

fn main() {
    begin_measurement();
    measured("watchdog-first", health::scenarios);
    measured("watchdog-repeat", health::scenarios);
    measured("typed-errors-first", bounded_errors);
    measured("typed-errors-repeat", bounded_errors);
    measured("settings-errors-first", settings_errors);
    measured("settings-errors-repeat", settings_errors);
    measured("communications-errors-first", communications_errors);
    measured("communications-errors-repeat", communications_errors);
    measured("tls-identity-first-and-retry", identity_retry);
    measured("navigation-errors-first", navigation_errors);
    measured("navigation-errors-repeat", navigation_errors);
    retained_sources();
    measured("collector-reset-first", collector_recovery);
    measured("collector-reset-repeat", collector_recovery);

    // A positive control proves the probe would observe an owned message.
    let before = ALLOCATOR.snapshot();
    let allocated = std::hint::black_box(String::from("owned failure diagnostic"));
    let after = ALLOCATOR.snapshot();
    after.validate_after(before).unwrap();
    assert!(after.alloc > before.alloc);
    assert!(after.no_allocator_calls_since(before).is_err());
    after.report(
        before,
        "motion-tracker",
        "allocating-control",
        "fault-propagation",
    );
    drop(allocated);
}
