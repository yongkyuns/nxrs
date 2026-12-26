# Operating system support

Use Rust `std` for files, sockets, time reads, threads and synchronization. This package supplies only additional operating-system operations, with one NuttX provider and independent admissions from the existing profile table.

- [Clock control](docs/clock.md) sets and adjusts the system wall clock.
- [System logging](docs/syslog.md) uses the native bounded RAM ring, with ordinary Rust file reads.
- [Execution support](docs/execution.md) handles scheduling, memory placement and optional resource observations.

These operations are synchronous. Applications retain their existing device and communications owners. Use the SDK’s patched Rust `libc` for POSIX and other supported NuttX calls. Native operations requiring target headers or chip-specific state stay in `src/platform/nuttx/ffi`.
