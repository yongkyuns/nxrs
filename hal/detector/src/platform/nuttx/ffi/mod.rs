//! SDK serialization and placement; execution owns the task coprocessor context.
use crate::DeviceError;
use std::sync::Mutex;

static COMPUTE: Mutex<()> = Mutex::new(());
unsafe extern "C" {
    fn detector_compute_cpus() -> i32;
    fn detector_affinity_get(mask: *mut u32) -> i32;
    fn detector_affinity_set(mask: u32) -> i32;
    fn detector_current_cpu() -> i32;
}
pub(super) fn cpus() -> u32 {
    unsafe { detector_compute_cpus() }.max(0) as u32
}
fn affinity() -> Result<u32, DeviceError> {
    let mut mask = 0;
    if unsafe { detector_affinity_get(&mut mask) } == 0 {
        Ok(mask)
    } else {
        Err(DeviceError::Model)
    }
}
fn pin(core: u32) -> Result<(), DeviceError> {
    if core >= cpus() || core >= 32 {
        return Err(DeviceError::Unsupported);
    }
    if unsafe { detector_affinity_set(1 << core) } != 0
        || affinity()? != 1 << core
        || unsafe { detector_current_cpu() } != core as i32
    {
        return Err(DeviceError::Model);
    }
    Ok(())
}
struct Placement {
    prior: u32,
    restored: bool,
}
impl Placement {
    fn enter(core: u32) -> Result<Self, DeviceError> {
        let mut guard = Self {
            prior: affinity()?,
            restored: false,
        };
        if let Err(error) = pin(core) {
            let _ = guard.restore();
            return Err(error);
        }
        Ok(guard)
    }
    fn restore(&mut self) -> Result<(), DeviceError> {
        if unsafe { detector_affinity_set(self.prior) } != 0 || affinity()? != self.prior {
            return Err(DeviceError::Model);
        }
        self.restored = true;
        Ok(())
    }
}
impl Drop for Placement {
    fn drop(&mut self) {
        if !self.restored {
            let _ = self.restore();
        }
    }
}
pub(super) fn run(core: Option<u32>, operation: impl FnOnce()) -> Result<(), DeviceError> {
    // A poisoned lease is a sticky failure, not permission to reuse uncertain
    // native state. Multiple detector owners serialize only numerical execution.
    let _exclusive = COMPUTE.lock().map_err(|_| DeviceError::Model)?;
    let mut placement = core.map(Placement::enter).transpose()?;
    os::execution::with_vector_context(operation);
    // The task coprocessor context is restored before releasing placement.
    placement.as_mut().map_or(Ok(()), Placement::restore)
}
