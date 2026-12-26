// The OS provides either a registered LCD or the legacy command/data bus.
// The profile selects the entire device interface at build time.
cfg_if::cfg_if! {
    if #[cfg(display_interface = "lcddev")] {
        mod lcd;
        use lcd as selected;
    } else {
        mod spi;
        use spi as selected;
    }
}

pub use selected::open;
