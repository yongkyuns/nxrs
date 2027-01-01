use super::super::sensor::{OK, Slot, admission};
use core::ffi::c_void;
use core::sync::atomic::Ordering;
use peripheral::camera::{Error, Mode, Sensor};

#[repr(C)]
pub(in crate::platform::nuttx) struct Methods {
    probe: extern "C" fn(*const c_void) -> i32,
    init: extern "C" fn(*const c_void) -> i32,
    uninit: extern "C" fn(*const c_void),
    start: extern "C" fn(*const c_void) -> i32,
    stop: extern "C" fn(*const c_void),
    quality: extern "C" fn(*const c_void) -> u8,
    set_quality: extern "C" fn(*const c_void, u8) -> i32,
}

unsafe extern "C" {
    fn camera_sensor_adapter_bind(
        context: *const c_void,
        methods: *const Methods,
        name: *const u8,
        name_len: usize,
        width: u16,
        height: u16,
        fps: u16,
        encoding: u8,
        quality: u8,
    ) -> *mut c_void;
    fn camera_sensor_adapter_forget();
    fn camera_sensor_wait_ms(ms: u32) -> i32;
}

pub(in crate::platform::nuttx) fn bind<S: Sensor + Send + 'static>(
    slot: &'static Slot<S>,
    name: &'static str,
    mode: Mode,
    encoding: u8,
    methods: &'static Methods,
) -> *mut c_void {
    // SAFETY: the static slot and methods outlive all callbacks. C translates
    // the mode into its target-header structures during registration.
    unsafe {
        camera_sensor_adapter_bind(
            (slot as *const Slot<S>).cast(),
            methods,
            name.as_ptr(),
            name.len(),
            mode.width,
            mode.height,
            mode.fps,
            encoding,
            mode.jpeg_quality.unwrap_or(0),
        )
    }
}

pub(in crate::platform::nuttx) fn forget() {
    // SAFETY: board registration failed and has never admitted a video file.
    unsafe { camera_sensor_adapter_forget() };
}

pub(in crate::platform::nuttx) fn wait(ms: u32) -> Result<(), Error> {
    if unsafe { camera_sensor_wait_ms(ms) } < 0 {
        Err(Error::Io)
    } else {
        Ok(())
    }
}

fn slot<S: Sensor + Send + 'static>(context: *const c_void) -> &'static Slot<S> {
    // SAFETY: the adapter only calls these functions with the static context
    // supplied together with this exact specialization in bind().
    unsafe { &*context.cast::<Slot<S>>() }
}

extern "C" fn probe<S: Sensor + Send + 'static>(context: *const c_void) -> i32 {
    slot::<S>(context).probe()
}
extern "C" fn init<S: Sensor + Send + 'static>(context: *const c_void) -> i32 {
    slot::<S>(context).init()
}
extern "C" fn uninit<S: Sensor + Send + 'static>(context: *const c_void) {
    slot::<S>(context).session.close();
    super::super::SENSOR_STARTUP_MIN_FPS.store(0, Ordering::Release);
}
extern "C" fn start<S: Sensor + Send + 'static>(context: *const c_void) -> i32 {
    slot::<S>(context)
        .session
        .start()
        .map_or_else(admission, |_| OK)
}
extern "C" fn stop<S: Sensor + Send + 'static>(context: *const c_void) {
    slot::<S>(context).session.stop();
}
extern "C" fn quality<S: Sensor + Send + 'static>(context: *const c_void) -> u8 {
    slot::<S>(context).quality.load(Ordering::Acquire)
}
extern "C" fn set_quality<S: Sensor + Send + 'static>(context: *const c_void, value: u8) -> i32 {
    slot::<S>(context).set_quality(value)
}

impl<S: Sensor + Send + 'static> Slot<S> {
    pub(in crate::platform::nuttx) const METHODS: Methods = Methods {
        probe: probe::<S>,
        init: init::<S>,
        uninit: uninit::<S>,
        start: start::<S>,
        stop: stop::<S>,
        quality: quality::<S>,
        set_quality: set_quality::<S>,
    };
}

/// The catalogue supplies only the selected concrete driver and controller
/// type. The native BSP calls these ABI functions during registration.
#[doc(hidden)]
#[macro_export]
macro_rules! native_sensor_factory {
    ($sensor:path, $controller:path, $frequency:expr) => {
        mod native_sensor {
            use core::ffi::c_void;
            type Slot = $crate::construction::SensorSlot<$sensor>;
            static SENSOR: Slot = Slot::new();
            const _: () = {
                assert!(Slot::MODE.width == $crate::STREAM_BUDGET.width);
                assert!(Slot::MODE.height == $crate::STREAM_BUDGET.height);
            };

            #[unsafe(no_mangle)]
            extern "C" fn camera_sensor_initialize(bus: *mut c_void) -> *mut c_void {
                // SAFETY: the BSP holds a master reference until registration
                // rollback or permanent endpoint teardown, and registers once.
                let Ok(controller) = (unsafe { <$controller>::from_raw(bus, $frequency) }) else {
                    return core::ptr::null_mut();
                };
                unsafe { SENSOR.bind(<$sensor>::new(controller)) }
            }

            #[unsafe(no_mangle)]
            extern "C" fn camera_sensor_forget() -> bool {
                // SAFETY: the BSP calls this only after capture_register failed.
                unsafe { SENSOR.forget() }
            }
        }
    };
}
