# Operating system support

Use Rust `std` for files, sockets, time reads, threads and synchronization. This package is limited to the established operating-system operations below. Application timers use [shared messaging](../shared/messaging/src/timer.rs); new OS-specific capability providers belong at the HAL boundary.

- [Clock control](docs/clock.md) sets and adjusts the system wall clock.
- [System logging](docs/syslog.md) uses libc syslog on Unix, with ordinary Rust file reads of NuttX RAMLOG.
- [Execution support](docs/execution.md) handles scheduling, memory placement and optional resource observations.
- `storage::space` queries the mounted filesystem's available and total bytes using POSIX `statvfs` or the Windows volume API. File operations remain in `std::fs`.

These operations are synchronous. Applications retain their existing device and communications owners. Use the SDK’s patched Rust `libc` for POSIX and other supported NuttX calls. Native operations requiring target headers or chip-specific state stay in `src/platform/nuttx/ffi`.
