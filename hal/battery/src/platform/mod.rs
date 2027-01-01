cfg_if::cfg_if! {
    if #[cfg(platform = "nuttx")] {
        pub mod nuttx;
        pub use nuttx as selected;
    } else {
        /// Fallback battery binding for profiles without a configured device.
        pub mod unbound;
        pub use unbound as selected;
    }
}

pub use selected as construction;
