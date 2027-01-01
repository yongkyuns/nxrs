//! NuttX owns its compute-context lease and reuses the Rust model behavior.
#[allow(unsafe_code)]
#[path = "ffi/mod.rs"]
mod ffi;

struct Kernel {
    engine: crate::model::pico::Engine,
    core: Option<u32>,
    failed: bool,
}
impl crate::model::pico::Kernel for Kernel {
    fn input(&mut self) -> Result<&mut [i8; crate::model::pico::INPUT_BYTES], crate::DeviceError> {
        if self.failed {
            return Err(crate::DeviceError::Model);
        }
        self.engine.input().map_err(|_| crate::DeviceError::Model)
    }

    fn run(
        &mut self,
        output: &mut [i8; crate::model::pico::OUTPUT_BYTES],
    ) -> Result<(), crate::DeviceError> {
        if self.failed {
            return Err(crate::DeviceError::Model);
        }
        let result = ffi::run(self.core, || self.engine.run(output));
        self.failed = result.is_err();
        result
    }
}
pub(crate) fn kernel() -> Result<impl crate::model::pico::Kernel, crate::DeviceError> {
    let core = option_env!("DETECTOR_COMPUTE_CORE")
        .map(str::parse::<u32>)
        .transpose()
        .map_err(|_| crate::DeviceError::Model)?;
    if ffi::cpus() > 1 && core.is_none() {
        return Err(crate::DeviceError::Unsupported);
    }
    if core.is_some_and(|core| core >= ffi::cpus()) {
        return Err(crate::DeviceError::Unsupported);
    }
    let engine = crate::model::pico::kernel()?;
    Ok(Kernel {
        engine,
        core,
        failed: false,
    })
}
/// Acquire the configured PICO detector and verify the requested capabilities.
pub fn open(config: crate::Config) -> Result<impl crate::Detector, crate::DeviceError> {
    crate::model::pico::with_kernel(config, kernel()?)
}
