use super::ffi;
pub use ::gpio::{Edge, Error};
#[path = "../../src/platform/nuttx/interrupt.rs"]
mod interrupt;
pub use interrupt::Interrupt;
