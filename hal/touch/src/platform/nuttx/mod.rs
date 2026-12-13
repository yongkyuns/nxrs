use super::events as nuttx;
use crate::{Error, Event, Point, Session};
use acquisition::{readiness, Worker};
use std::{
    fs::OpenOptions,
    io::{self, Read},
    os::unix::fs::OpenOptionsExt,
    sync::atomic::{AtomicBool, Ordering},
};

#[allow(unsafe_code)]
mod ffi;

static TAKEN: AtomicBool = AtomicBool::new(false);

#[cfg(not(test))]
const DEVICE_PATH: &str = env!("TOUCH_DEVICE");
#[cfg(test)]
const DEVICE_PATH: &str = "/dev/null";

struct Lease;
impl Drop for Lease {
    fn drop(&mut self) {
        TAKEN.store(false, Ordering::Release);
    }
}

struct Touch(Worker<readiness::Cancel, Error>);

impl Session for Touch {
    fn is_finished(&self) -> bool {
        self.0.is_finished()
    }

    fn request_stop(&mut self) -> Result<(), Error> {
        self.0.request_stop().map_err(|_| Error::Io)
    }

    fn join(&mut self) -> Result<(), Error> {
        self.0.stop_and_join(Error::Io)
    }
}

pub fn open(sink: impl FnMut(Event) -> bool + Send + 'static) -> Result<impl Session, Error> {
    open_path(DEVICE_PATH, sink)
}

fn open_path(
    path: &str,
    sink: impl FnMut(Event) -> bool + Send + 'static,
) -> Result<impl Session, Error> {
    if TAKEN.swap(true, Ordering::AcqRel) {
        return Err(Error::Busy);
    }
    // Retain ownership through sink destruction even when native setup fails.
    let pending = (sink, Lease);
    let layout = ffi::layout();
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(layout.nonblock)
        .open(path)
        .map_err(|_| Error::Io)?;
    // Retire the sink, then its descriptor, before admitting another owner.
    let delivery = (pending.0, file, pending.1);
    let cancel = readiness::Cancel::new(nuttx::pipe).map_err(|_| Error::Io)?;
    let wake = cancel.reader.clone();
    Worker::start("touch", 2560, cancel, (), move |stop, _| {
        let mut delivery = delivery;
        let (sink, file, _lease) = &mut delivery;
        let mut bytes = [0; 64];
        let mut finger = None;
        let frame = &mut bytes[..layout.size.into()];
        while !stop.load(Ordering::Acquire) {
            if !readiness::wait(file, &wake, nuttx::wait).map_err(|_| Error::Io)? {
                break;
            }
            match file.read(frame) {
                Ok(n) if n == frame.len() => {
                    if let Some(event) = report(frame, &layout, &mut finger)? {
                        if !sink(event) {
                            break;
                        }
                    }
                }
                Ok(_) => return Err(Error::InvalidReport),
                Err(e)
                    if matches!(
                        e.kind(),
                        io::ErrorKind::Interrupted | io::ErrorKind::WouldBlock
                    ) => {}
                Err(_) => return Err(Error::Io),
            }
        }
        Ok(())
    })
    .map(Touch)
    .map_err(|_| Error::Io)
}

#[cfg(all(test, not(target_os = "nuttx")))]
mod tests;

fn report(
    frame: &[u8],
    layout: &ffi::Layout,
    finger: &mut Option<u8>,
) -> Result<Option<Event>, Error> {
    if frame[..4] != 1_i32.to_ne_bytes() {
        return Err(Error::InvalidReport);
    }
    let point = &frame[usize::from(layout.point)..];
    let id = point[usize::from(layout.id)];
    let flags = point[usize::from(layout.flags)];
    if flags & layout.up != 0 {
        return Ok(finger.take().map(|_| Event::Released));
    }
    if flags & layout.position == 0 || flags & (layout.down | layout.movement) == 0 {
        return Ok(None);
    }
    let coordinate = |offset: u8| {
        let offset = usize::from(offset);
        u16::try_from(i16::from_ne_bytes([point[offset], point[offset + 1]]))
            .map_err(|_| Error::InvalidReport)
    };
    let position = Point {
        x: coordinate(layout.x)?,
        y: coordinate(layout.y)?,
    };
    // A sampled controller can first report a contact while it is moving.
    let previous = finger.replace(id);
    Ok(Some(if previous != Some(id) || flags & layout.down != 0 {
        Event::Pressed(position)
    } else {
        Event::Moved(position)
    }))
}
