use crate::{
    Error, Py260, Revision,
    session::{Admission, Session},
};
use core::ffi::c_void;
use core::sync::atomic::{AtomicU8, Ordering};
use embedded_hal::i2c::{ErrorKind, ErrorType, I2c, Operation};

#[allow(unsafe_code)]
mod ffi;

#[derive(Clone, Copy, Debug)]
struct NativeError(i32);
impl embedded_hal::i2c::Error for NativeError {
    fn kind(&self) -> ErrorKind {
        ErrorKind::Other
    }
}

struct Bus(*mut c_void);
impl ErrorType for Bus {
    type Error = NativeError;
}
impl I2c for Bus {
    fn transaction(&mut self, address: u8, ops: &mut [Operation<'_>]) -> Result<(), NativeError> {
        let result = match ops {
            [Operation::Write(write)] => ffi::transfer(self.0, address, write, &mut []),
            [Operation::Write(write), Operation::Read(read)] => {
                ffi::transfer(self.0, address, write, read)
            }
            [Operation::Read(read)] => ffi::transfer(self.0, address, &[], read),
            [] => 0,
            _ => return Err(NativeError(INVALID)),
        };
        if result < 0 {
            Err(NativeError(result))
        } else {
            Ok(())
        }
    }
}

// One permanent native sensor. Control admission excludes concurrent native
// ioctls and capture starts without a blocking operation in the frame ISR.
static REVISION: AtomicU8 = AtomicU8::new(0);
static QUALITY: AtomicU8 = AtomicU8::new(81);
static SESSION: Session = Session::new();

const OK: i32 = 0;
const INVALID: i32 = 1;
const UNAVAILABLE: i32 = 2;
const BUSY: i32 = 3;
const CLOSED: i32 = 4;

fn error(e: Error<NativeError>) -> i32 {
    match e {
        Error::Bus(e) | Error::Wait(e) => e.0,
        Error::Unsupported => UNAVAILABLE,
        Error::InvalidQuality => INVALID,
    }
}

fn admission(e: Admission) -> i32 {
    match e {
        Admission::Busy => BUSY,
        Admission::Closed => CLOSED,
    }
}

fn revision() -> Option<Revision> {
    match REVISION.load(Ordering::Acquire) {
        1 => Some(Revision::Legacy),
        2 => Some(Revision::Current),
        _ => None,
    }
}

#[allow(unsafe_code)]
#[unsafe(no_mangle)]
extern "C" fn py260_probe(bus: *mut c_void) -> i32 {
    match Py260::new(Bus(bus)).probe() {
        Ok(revision) => {
            REVISION.store(
                if revision == Revision::Legacy { 1 } else { 2 },
                Ordering::Release,
            );
            OK
        }
        Err(e) => error(e),
    }
}

#[allow(unsafe_code)]
#[unsafe(no_mangle)]
extern "C" fn py260_init(bus: *mut c_void) -> i32 {
    if let Err(e) = SESSION.init() {
        return admission(e);
    }
    let status = py260_probe(bus);
    if status != OK {
        SESSION.finish(false);
        return status;
    }
    let Some(revision) = revision() else {
        SESSION.finish(false);
        return UNAVAILABLE;
    };
    let mut driver = Py260::new(Bus(bus));
    let result = driver
        .configure_qvga(revision, |ms| {
            let status = ffi::wait(ms);
            if status < 0 {
                Err(NativeError(status))
            } else {
                Ok(())
            }
        })
        .and_then(|_| driver.set_jpeg_quality(revision, QUALITY.load(Ordering::Acquire)));
    SESSION.finish(result.is_ok());
    result.map_or_else(error, |_| OK)
}

#[allow(unsafe_code)]
#[unsafe(no_mangle)]
extern "C" fn py260_uninit() {
    SESSION.close();
}

#[allow(unsafe_code)]
#[unsafe(no_mangle)]
extern "C" fn py260_start() -> i32 {
    SESSION.start().map_or_else(admission, |_| OK)
}

#[allow(unsafe_code)]
#[unsafe(no_mangle)]
extern "C" fn py260_stop() {
    SESSION.stop();
}

#[allow(unsafe_code)]
#[unsafe(no_mangle)]
extern "C" fn py260_quality() -> u8 {
    QUALITY.load(Ordering::Acquire)
}

#[allow(unsafe_code)]
#[unsafe(no_mangle)]
extern "C" fn py260_set_quality(bus: *mut c_void, quality: i32) -> i32 {
    let Ok(quality) = u8::try_from(quality) else {
        return INVALID;
    };
    if !(1..=100).contains(&quality) {
        return INVALID;
    }
    if let Err(e) = SESSION.control() {
        return admission(e);
    }
    let status = match revision() {
        Some(revision) => match Py260::new(Bus(bus)).set_jpeg_quality(revision, quality) {
            Ok(()) => {
                QUALITY.store(quality, Ordering::Release);
                OK
            }
            Err(e) => error(e),
        },
        None => CLOSED,
    };
    SESSION.finish(true);
    status
}
