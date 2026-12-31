use std::{io, marker::PhantomData};

pub(crate) struct Timer<F>(PhantomData<F>);

impl<F: Fn() + Send + Sync + 'static> Timer<F> {
    pub(crate) fn start(_: i32, _: bool, _: F) -> io::Result<Self> {
        Err(io::ErrorKind::Unsupported.into())
    }

    pub(crate) fn cancel(&mut self) -> io::Result<()> {
        Ok(())
    }
}
