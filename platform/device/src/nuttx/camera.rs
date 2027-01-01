//! Named access to the HAL's configured native camera.
// Native lower-half symbols are consumed by the BSP link.
#[cfg(feature = "py260")]
extern crate py260 as _;

include!(concat!(env!("OUT_DIR"), "/camera_config.rs"));
