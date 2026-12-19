cfg_if::cfg_if! {
    if #[cfg(platform = "nuttx")] {
        mod nuttx;
        use nuttx as selected;
    } else {
        mod unbound;
        use unbound as selected;
    }
}

pub use selected::{
    connect, connect_managed, connect_managed_wake, connect_managed_with_ingress, LINK_AVAILABLE,
};
