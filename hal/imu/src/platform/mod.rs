//! Select one implementation from the validated profile binding.
#[allow(
    dead_code,
    reason = "Bound providers may reuse only the optional secondary accessor."
)]
/// Unbound provider for profiles without a selected hardware capability.
pub mod unbound;

cfg_if::cfg_if! {
    if #[cfg(platform = "nuttx")] {
        #[cfg(not(test))]
        use {::gpio as gpio_resource, acquisition::nuttx as events};
        pub mod nuttx;
        pub use nuttx as selected;
    } else if #[cfg(platform = "mock")] {
        pub mod mock;
        pub use mock as selected;
    } else if #[cfg(platform = "simulation")] {
        pub mod simulation;
        pub use simulation as selected;
    } else {
        pub use unbound as selected;
    }
}
pub use selected as construction;
