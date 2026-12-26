// The OS provides either a registered LCD or the legacy command/data bus.
// The profile selects the entire device interface at build time.
cfg_if::cfg_if! {
    if #[cfg(display_interface = "lcddev")] {
        mod lcddev;
        use lcddev as selected;
    } else if #[cfg(display_interface = "ili9342c-spi")] {
        mod ili9342c_spi;
        use ili9342c_spi as selected;
    } else {
        compile_error!("A NuttX display profile must select its interface");
    }
}

#[cfg(all(display_interface = "lcddev", display_interface = "ili9342c-spi"))]
compile_error!("A NuttX display profile must select one interface");

pub use selected::open;
