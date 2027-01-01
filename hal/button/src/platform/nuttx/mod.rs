use crate::{ownership::Lease, source, Error, Event, Session};
use acquisition::{nuttx, readiness, Worker};
use std::{fs::File, os::fd::AsRawFd};

#[allow(unsafe_code)]
mod ffi;

struct Input(Worker<readiness::Cancel, Error>);

impl Session for Input {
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

/// Acquire the configured momentary button and deliver state in task context.
pub fn open(
    sink: impl FnMut(Event) -> messaging::DeliveryResult<Event> + Send + 'static,
) -> Result<impl Session, Error> {
    let index = env!("BUTTON_INDEX")
        .parse::<u32>()
        .map_err(|_| Error::InvalidButton)?;
    let mask = 1u32.checked_shl(index).ok_or(Error::InvalidButton)?;
    let lease = Lease::acquire()?;
    // Preserve ownership through the destruction of the callback and file.
    let pending = (sink, lease);
    let file = File::open(env!("BUTTON_DEVICE")).map_err(|_| Error::Io)?;
    let delivery = (pending.0, file, pending.1);
    let fd = delivery.1.as_raw_fd();
    if ffi::supported(fd)? & mask == 0 {
        return Err(Error::InvalidButton);
    }
    ffi::select(fd, mask)?;
    let cancel = readiness::Cancel::new(nuttx::pipe).map_err(|_| Error::Io)?;
    let wake = cancel.reader.clone();
    Worker::start("button", 2560, cancel, (), move |stop, _| {
        let mut delivery = delivery;
        source::collect(
            &mut delivery.1,
            mask,
            stop,
            |file| readiness::wait(file, &wake, nuttx::wait),
            acquisition::monotonic_us,
            &mut delivery.0,
        )
    })
    .map(Input)
    .map_err(|_| Error::Io)
}
