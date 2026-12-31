//! Select a provider at the capability boundary.
cfg_if::cfg_if! {
    if #[cfg(platform = "nuttx")] {
        #[allow(unsafe_code)]
        mod nuttx;
        use nuttx as selected;
    } else if #[cfg(platform = "linux")] {
        mod linux;
        use linux as selected;
    } else if #[cfg(platform = "macos")] {
        mod macos;
        use macos as selected;
    } else if #[cfg(platform = "windows")] {
        mod windows;
        use windows as selected;
    } else if #[cfg(platform = "mock")] {
        mod mock;
        use mock as selected;
    } else {
        mod unbound;
        use unbound as selected;
    }
}

pub(crate) use selected::Timer;
