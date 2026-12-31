//! Select the native logging provider at the capability boundary.
cfg_if::cfg_if! {
    if #[cfg(platform = "nuttx")] {
        mod nuttx;
        use nuttx as selected;
    } else if #[cfg(platform = "linux")] {
        mod linux;
        use linux as selected;
    } else if #[cfg(platform = "macos")] {
        mod macos;
        #[allow(dead_code)]
        mod unbound;
        use macos as selected;
    } else {
        mod unbound;
        use unbound as selected;
    }
}

pub use selected::{open, prepare, write, Reader};
