//! Admission without a selected backend: public contracts remain usable, but
//! no SDK, entropy source or connection can be acquired.
pub(crate) use crate::stream::shutdown_tcp as retire_tcp;
use crate::{Certificates, Error, Stream, TimeLease};
use std::io::{self, Read, Write};
use std::marker::PhantomData;
use std::net::{SocketAddrV4, TcpStream};
use std::rc::Rc;

pub struct Identity {
    _private: PhantomData<Rc<()>>,
}
pub struct Connection<'a, T: Stream = TcpStream> {
    _transport: PhantomData<T>,
    _identity: &'a mut Identity,
}
pub fn open() -> Result<Identity, Error> {
    Err(Error::Unsupported)
}
pub(crate) fn tcp_begin(_: SocketAddrV4, _: Option<std::num::NonZeroU32>) -> io::Result<TcpStream> {
    Err(io::ErrorKind::Unsupported.into())
}
pub(crate) fn tcp_ready(_: &TcpStream) -> io::Result<bool> {
    Err(io::ErrorKind::Unsupported.into())
}
impl Identity {
    /// A profile without a TLS provider cannot open pinned client sessions.
    pub const SUPPORTS_PINNED_CLIENT: bool = false;

    /// Whether this provider implements authenticated BLE pairing streams.
    #[cfg(feature = "pairing")]
    pub const SUPPORTS_PAIRING: bool = false;

    pub fn reserve_connection_buffers(&mut self, _: usize) -> Result<(), Error> {
        Err(Error::Unsupported)
    }
    pub fn reserve_reconnect_memory(&mut self, _: usize, _: bool) -> Result<(), Error> {
        Err(Error::Unsupported)
    }

    pub fn request(&self, _: &str, output: &mut [u8]) -> Result<usize, Error> {
        output.fill(0);
        Err(Error::Unsupported)
    }
    pub fn refresh_entropy(&self) -> Result<(), Error> {
        Err(Error::Unsupported)
    }
    pub fn configure(&mut self, _: Certificates<'_>, _: &TimeLease) -> Result<(), Error> {
        Err(Error::Unsupported)
    }
    pub fn renew(
        &self,
        _: Certificates<'_>,
        _: &TimeLease,
        _: impl FnMut() -> Result<(), Error>,
    ) -> Result<(), Error> {
        Err(Error::Unsupported)
    }
    pub fn accept<'a>(&'a self, _: TcpStream, _: TimeLease) -> Result<Connection<'a>, Error> {
        Err(Error::Unsupported)
    }
    #[cfg(feature = "pairing")]
    pub fn pairing_key(&self) -> Result<[u8; 32], Error> {
        Err(Error::Unsupported)
    }
    #[cfg(feature = "pairing")]
    pub fn accept_pairing<'a, T: Stream>(
        &'a self,
        _: T,
        _: &[u8; 32],
    ) -> Result<Connection<'a, T>, Error> {
        Err(Error::Unsupported)
    }
    pub fn accept_stream<'a, T: Stream>(
        &'a self,
        _: T,
        _: TimeLease,
    ) -> Result<Connection<'a, T>, Error> {
        Err(Error::Unsupported)
    }
    pub fn connect_pinned<T: Stream>(
        &self,
        _: T,
        _: [u8; 32],
        _: std::time::Duration,
    ) -> Result<Connection<'_, T>, Error> {
        Err(Error::Unsupported)
    }
}
impl<T: Stream> Connection<'_, T> {
    pub fn read_wait_until(&self) -> Option<std::time::Instant> {
        None
    }

    pub fn read_when_input(&mut self, output: &mut [u8]) -> io::Result<usize> {
        self.read(output)
    }

    pub fn read_step(&mut self, output: &mut [u8]) -> io::Result<crate::ReadStep> {
        output.fill(0);
        Err(io::ErrorKind::Unsupported.into())
    }

    pub fn poll(&mut self) -> Result<bool, Error> {
        Err(Error::Unsupported)
    }
    pub fn refresh_time(&mut self, _: TimeLease) -> Result<(), Error> {
        Err(Error::Unsupported)
    }
    pub fn close(&mut self) -> Result<bool, Error> {
        Err(Error::Unsupported)
    }
}
impl<T: Stream> Read for Connection<'_, T> {
    fn read(&mut self, output: &mut [u8]) -> io::Result<usize> {
        output.fill(0);
        Err(io::ErrorKind::Unsupported.into())
    }
}
impl<T: Stream> Write for Connection<'_, T> {
    fn write(&mut self, _: &[u8]) -> io::Result<usize> {
        Err(io::ErrorKind::Unsupported.into())
    }
    fn flush(&mut self) -> io::Result<()> {
        Err(io::ErrorKind::Unsupported.into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn unbound_acquisition_refuses_without_a_native_backend() {
        fn stream<T: Read + Write>() {}
        stream::<Connection<'_>>();
        assert!(matches!(crate::open(), Err(Error::Unsupported)));
    }
}
