//! Select the OS once; explicit NuttX profile bindings admit individual operations.
cfg_if::cfg_if! {
    if #[cfg(platform = "nuttx")] {
        mod nuttx;
        use nuttx as selected;
    } else if #[cfg(target_os = "linux")] {
        mod linux;
        use linux as selected;
    } else if #[cfg(target_os = "macos")] {
        mod macos;
        use macos as selected;
    } else if #[cfg(target_os = "windows")] {
        mod windows;
        use windows as selected;
    } else {
        use unbound as selected;
    }
}
pub(crate) mod unbound;

pub(crate) use selected::{clock, execution, storage, syslog, timer};
