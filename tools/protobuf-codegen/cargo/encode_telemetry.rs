// Capabilities with optional telemetry need no generator in other builds.
#[cfg(feature = "telemetry")]
include!("encode.rs");

#[cfg(not(feature = "telemetry"))]
fn main() {}
