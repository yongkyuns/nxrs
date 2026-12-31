//! NuttX routes SIGEV_THREAD notifications through the configured LPWORK task.
use std::{
    ffi::c_void,
    io,
    ptr::NonNull,
    sync::atomic::{AtomicBool, Ordering},
};

mod ffi;

struct Callback<F> {
    active: AtomicBool,
    running: AtomicBool,
    call: F,
}

pub(crate) struct Timer<F: Fn() + Send + Sync + 'static> {
    handle: Option<NonNull<c_void>>,
    callback: Option<NonNull<Callback<F>>>,
    destroy_error: i32,
}

unsafe extern "C" fn deliver<F: Fn() + Send + Sync + 'static>(value: ffi::SignalValue) {
    // SAFETY: the owner retains this shared context until native disarm joins
    // the deferred callback. A failed retirement retains the context.
    let state = unsafe { &*value.pointer.cast::<Callback<F>>() };
    if state.running.swap(true, Ordering::AcqRel) {
        return;
    }
    if state.active.load(Ordering::Acquire) {
        (state.call)();
    }
    state.running.store(false, Ordering::Release);
}

impl<F: Fn() + Send + Sync + 'static> Timer<F> {
    pub(crate) fn start(milliseconds: i32, repeat: bool, callback: F) -> io::Result<Self> {
        let context = NonNull::from(Box::leak(Box::new(Callback {
            active: AtomicBool::new(true),
            running: AtomicBool::new(false),
            call: callback,
        })));
        let mut raw = std::ptr::null_mut();
        // SAFETY: Rust owns the heap allocation through context until
        // successful retirement. The native timer starts disarmed.
        let result = status(unsafe {
            ffi::timer_create_callback(context.as_ptr().cast(), deliver::<F>, &mut raw)
        });
        if let Err(error) = result {
            // SAFETY: failed creation retains no callback pointer.
            unsafe { drop(Box::from_raw(context.as_ptr())) };
            return Err(error);
        }
        let mut timer = Self {
            handle: Some(NonNull::new(raw).expect("NuttX timer_create returned null")),
            callback: Some(context),
            destroy_error: 0,
        };
        // SAFETY: the owned timer and published context are live.
        let result = status(unsafe {
            ffi::timer_configure(raw, milliseconds, if repeat { milliseconds } else { 0 })
        });
        if let Err(error) = result {
            let _ = timer.cancel();
            return Err(error);
        }
        Ok(timer)
    }

    pub(crate) fn cancel(&mut self) -> io::Result<()> {
        let Some(handle) = self.handle else {
            return status(self.destroy_error);
        };
        let context = self.callback.expect("timer context missing");
        // SAFETY: this owner retains the context through disarm and delete.
        let state = unsafe { context.as_ref() };
        state.active.store(false, Ordering::Release);
        // SAFETY: disarm cancels the watchdog and synchronously cancels/joins
        // notification work in the qualified single LPWORK configuration.
        status(unsafe { ffi::timer_configure(handle.as_ptr(), 0, 0) })?;
        if state.running.load(Ordering::Acquire) {
            // Reject reentrant retirement from the callback itself.
            return Err(io::ErrorKind::WouldBlock.into());
        }
        // SAFETY: the watchdog is disarmed and no callback can be executing.
        self.handle = None;
        self.destroy_error = unsafe { ffi::timer_destroy(handle.as_ptr()) };
        // A failed deletion may already have released the native reference.
        // Never retry an uncertain handle or reclaim its callback allocation.
        status(self.destroy_error)?;
        self.callback = None;
        // SAFETY: native disarm and deletion completed, and no deferred
        // invocation is running or can begin.
        unsafe { drop(Box::from_raw(context.as_ptr())) };
        Ok(())
    }
}

impl<F: Fn() + Send + Sync + 'static> Drop for Timer<F> {
    fn drop(&mut self) {
        // Failed native retirement retains the raw allocation. active is
        // already false, and any late invocation can safely observe it.
        let _ = self.cancel();
    }
}

fn status(error: i32) -> io::Result<()> {
    if error == 0 {
        Ok(())
    } else {
        Err(io::Error::from_raw_os_error(error))
    }
}
