#[cfg(not(os_support = "time"))]
pub(crate) mod clock;
#[cfg(not(os_support = "execution"))]
pub(crate) mod execution;
#[cfg(not(os_support = "syslog"))]
pub(crate) mod syslog;
