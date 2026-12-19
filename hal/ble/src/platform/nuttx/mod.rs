//! NuttX acquisition and process-global scan lease.
#![deny(unsafe_op_in_unsafe_fn)]

use crate::platform::runtime::worker::Lease;
#[cfg(not(test))]
use crate::platform::runtime::worker::Worker;
#[cfg(not(test))]
use crate::Error;
#[cfg(not(test))]
use crate::Event;

mod native;
#[cfg_attr(test, allow(dead_code))]
mod peers;
#[cfg(test)]
mod tests;

#[cfg(not(test))]
pub(crate) fn open<S: FnMut(Event) -> messaging::DeliveryResult<Event> + Send + 'static>(
    sink: S,
) -> Result<Worker, Error> {
    Worker::start_with_stack(native::Native::new(), sink, Lease::acquire()?, 8192)
}

#[cfg(not(test))]
pub(crate) mod gatt;

pub(crate) fn gatt_driver<const N: usize>(
    wake: impl Fn() + Send + Sync + 'static,
) -> Result<impl crate::gatt::Driver<N>, crate::Error> {
    #[cfg(test)]
    type Backend = crate::platform::runtime::gatt_driver::tests::FakeBackend;
    #[cfg(not(test))]
    type Backend = gatt::Executor;
    crate::platform::runtime::gatt_driver::open_with::<
        N,
        Backend,
        crate::platform::runtime::gatt_driver::NativePeer,
        _,
    >(wake)
}

#[cfg(all(feature = "peripheral", not(test)))]
mod peripheral;
#[cfg(all(feature = "peripheral", test))]
pub(crate) use crate::platform::unavailable_peripheral::open as open_peripheral;
#[cfg(all(feature = "peripheral", not(test)))]
pub(crate) use peripheral::open_peripheral;

#[cfg(feature = "peripheral")]
pub(crate) const PERIPHERAL_AVAILABLE: bool = cfg!(not(test));
