//! Select the provider from the resolved profile.
cfg_if::cfg_if! {
    if #[cfg(platform = "nuttx")] {
        mod nuttx;
        use nuttx as selected;
    } else {
        mod unbound;
        use unbound as selected;
    }
}

#[cfg(feature = "probe")]
pub use selected::snapshot;
pub use selected::{configure_current, split_heap_available, with_vector_context, HeapCopy};
