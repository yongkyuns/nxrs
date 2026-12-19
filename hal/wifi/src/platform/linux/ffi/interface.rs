use std::ffi::{c_char, c_uint, CString};
use std::num::NonZeroU32;

unsafe extern "C" {
    fn if_nametoindex(name: *const c_char) -> c_uint;
}

pub(super) fn index(name: &str) -> Option<NonZeroU32> {
    let name = CString::new(name).ok()?;
    // SAFETY: the name remains valid for the synchronous OS lookup.
    NonZeroU32::new(unsafe { if_nametoindex(name.as_ptr()) })
}
