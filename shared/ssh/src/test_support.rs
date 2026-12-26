//! Exercise the production managed-session owner with controlled native calls.
#[cfg(all(unix, not(target_os = "nuttx")))]
#[allow(dead_code)]
#[path = "platform/nuttx/mod.rs"]
mod provider;
