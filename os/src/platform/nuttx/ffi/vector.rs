//! Calling-task numerical coprocessor state. NuttX saves it on context switch.
unsafe extern "C" {
    fn execution_vector_enabled() -> i32;
    fn execution_vector_set(enabled: i32);
}

struct Context {
    previous: bool,
}

impl Context {
    fn enter() -> Self {
        // SAFETY: the selected chip binding observes the current task.
        let previous = unsafe { execution_vector_enabled() } != 0;
        if !previous {
            unsafe { execution_vector_set(1) };
        }
        Self { previous }
    }
}

impl Drop for Context {
    fn drop(&mut self) {
        if !self.previous {
            // SAFETY: the synchronous operation has returned or unwound.
            unsafe { execution_vector_set(0) };
        }
    }
}

/// Keep the calling task's vector coprocessor enabled for synchronous work.
pub fn with_vector_context<T>(operation: impl FnOnce() -> T) -> T {
    let _context = Context::enter();
    operation()
}
