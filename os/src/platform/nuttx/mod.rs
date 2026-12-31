#[allow(unsafe_code)]
mod ffi;
pub(crate) use crate::unix_storage as storage;

#[cfg(os_support = "time")]
pub(crate) mod clock;
#[cfg(not(os_support = "time"))]
pub(crate) use super::unbound::clock;
#[cfg(os_support = "execution")]
pub(crate) mod execution;
#[cfg(not(os_support = "execution"))]
pub(crate) use super::unbound::execution;
#[cfg(os_support = "syslog")]
pub(crate) mod syslog;
#[cfg(not(os_support = "syslog"))]
pub(crate) use super::unbound::syslog;

#[cfg(os_support = "timer")]
pub(crate) mod timer;
#[cfg(not(os_support = "timer"))]
pub(crate) use super::unbound::timer;
