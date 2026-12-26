//! Construct the selected one-shot temperature sensor over its I²C resource.
use ::i2c as resource;
use ::i2c as resources;
use ::temperature::{construction::Instance, Device, DeviceError};

macro_rules! declare_device {
    ($name:ident, $_id:literal, $driver:ty, $_resource:ty, $_open:path, $binding:expr, $_irq:expr, $_reference:tt) => {
        static $name: Instance<$driver, (resource::Config<'static>, u8)> =
            Instance::new($binding, |(config, address)| {
                let bus = resource::Bus::open(config).map_err(|_| DeviceError::Io)?;
                Ok(<$driver>::new(bus, address))
            });
    };
}

include!(concat!(env!("OUT_DIR"), "/temperature_config.rs"));
