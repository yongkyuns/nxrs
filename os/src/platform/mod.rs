//! Select the OS once; explicit profile bindings admit individual operations.
cfg_if::cfg_if! {
    if #[cfg(platform = "nuttx")] {
        mod nuttx;
        use nuttx as selected;
    } else {
        use unbound as selected;
    }
}
mod unbound;

pub(crate) use selected::{clock, execution, syslog};
