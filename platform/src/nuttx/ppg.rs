//! Construct the selected optical driver from validated SPI and exposure settings.
use ::ppg::{construction::Instance, Device, DeviceError};
use ::spi as spi_resource;

mod resources {
    use super::{spi_resource, DeviceError};

    pub(crate) type Spi = spi_resource::Device;
    pub(crate) type SpiResource = spi_resource::Config<'static>;

    pub(crate) fn open_spi(config: SpiResource) -> Result<Spi, DeviceError> {
        spi_resource::Device::open(config).map_err(|_| DeviceError::Io)
    }
}

macro_rules! declare_device {
    ($name:ident, $id:literal, $sensor:ty, $resource:ty, $open:path, $binding:expr,
     $irq:expr, $_reference:tt, ppg = ($led:literal, $current:literal, $rate:literal,
                                        $range:literal, $capacitance:literal)) => {
        static $name: Instance<$sensor, $resource> = Instance::new(
            $id,
            $irq,
            $binding,
            <$sensor>::profile_settings($led, $current, $rate, $range, $capacitance),
            |binding| $open(binding).map(<$sensor>::new),
        );
    };
}

include!(concat!(env!("OUT_DIR"), "/ppg_config.rs"));
