// SPDX-License-Identifier: MIT
//! Helpers shared only by these independent benchmark executables.
use std::process::ExitCode;

pub fn exit(passed: bool) -> ExitCode {
    ExitCode::from(u8::from(!passed))
}

#[derive(Clone, Copy)]
#[repr(u32)]
pub enum Phase {
    Before,
    Live,
    After,
}

#[inline]
pub fn observe(phase: Phase) {
    #[cfg(feature = "observe")]
    {
        unsafe extern "C" {
            fn std_overhead_observe(phase: u32);
        }
        // Only the instrumented target build links the NuttX heap observer.
        unsafe { std_overhead_observe(phase as u32) };
    }
    #[cfg(not(feature = "observe"))]
    let _ = phase;
}
