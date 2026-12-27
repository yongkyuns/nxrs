#[cfg(not(os_support = "time"))]
pub(crate) mod clock;
#[cfg(not(os_support = "execution"))]
pub(crate) mod execution;
#[cfg(not(os_support = "syslog"))]
#[allow(dead_code)] // Unix hosts use only the unavailable reader.
pub(crate) mod syslog;
