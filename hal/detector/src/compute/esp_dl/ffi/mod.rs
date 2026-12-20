use std::ptr::NonNull;
pub const INPUT_BYTES: usize = 224 * 224 * 3;
pub const OUTPUT_BYTES: usize = (28 * 28 + 14 * 14 + 7 * 7) * 33;
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    Model,
}
unsafe extern "C" {
    fn pico_create() -> *mut std::ffi::c_void;
    fn pico_destroy(engine: *mut std::ffi::c_void);
    fn pico_input(engine: *mut std::ffi::c_void) -> *mut i8;
    fn pico_run(engine: *mut std::ffi::c_void, output: *mut i8);
}
/// One synchronous SDK graph. It has no callbacks, background tasks, or shared
/// mutable state. An exclusive Rust owner supplies all calls and joins its
/// worker before dropping the graph.
pub struct Engine {
    pointer: NonNull<std::ffi::c_void>,
}
// SAFETY: the synchronous graph has exclusively owned tensors/ops; no SDK task,
// callback or thread-local lifetime is retained. All access requires &mut self.
unsafe impl Send for Engine {}
impl Engine {
    pub fn new() -> Result<Self, Error> {
        // SAFETY: the SDK constructor needs no borrowed state.
        NonNull::new(unsafe { pico_create() })
            .map(|pointer| Self { pointer })
            .ok_or(Error::Model)
    }
    pub fn input(&mut self) -> Result<&mut [i8; INPUT_BYTES], Error> {
        // SAFETY: the validated fixed graph reserves its entire input tensor
        // inside its owned arena. The mutable borrow excludes run and teardown.
        let pointer = NonNull::new(unsafe { pico_input(self.pointer.as_ptr()) })
            .ok_or(Error::Model)?;
        Ok(unsafe { &mut *pointer.as_ptr().cast::<[i8; INPUT_BYTES]>() })
    }
    pub fn run(&mut self, output: &mut [i8; OUTPUT_BYTES]) {
        // SAFETY: the input was written under the exclusive owner. The graph
        // executes synchronously, retains neither output nor callback state.
        unsafe { pico_run(self.pointer.as_ptr(), output.as_mut_ptr()) }
    }
}
impl Drop for Engine {
    fn drop(&mut self) {
        // SAFETY: exactly one matching destructor; &mut ownership rules exclude
        // concurrent run, and the SDK never creates an asynchronous callback.
        unsafe { pico_destroy(self.pointer.as_ptr()) }
    }
}
