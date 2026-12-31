//! Mounted-volume queries follow the OS of the compiled target.
cfg_if::cfg_if! {
    if #[cfg(target_os = "nuttx")] {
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
        mod unbound;
        use unbound as selected;
    }
}

pub use selected::space;
