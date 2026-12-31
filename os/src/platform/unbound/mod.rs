#[cfg(not(os_support = "time"))]
pub(crate) mod clock;
#[cfg(not(os_support = "execution"))]
pub(crate) mod execution;
#[allow(dead_code)]
pub(crate) mod storage;
#[cfg(not(os_support = "syslog"))]
#[allow(dead_code)] // Unix hosts use only the unavailable reader.
pub(crate) mod syslog;

#[cfg(not(os_support = "timer"))]
#[allow(dead_code)]
pub(crate) mod timer;
