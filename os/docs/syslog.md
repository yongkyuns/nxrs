# System logging

Applications and libraries use the Rust `log` facade. Call
`logging::init(log::LevelFilter::Info)` once at application startup. Logs go to
Unix `syslog()` on Linux, macOS, and admitted NuttX profiles. The operating
system owns retention. On NuttX, native C diagnostics and Rust messages share
RAMLOG; on Linux and macOS use the system's logging facilities. An unbound
profile uses standard error, or an existing embedding caller's logger.

## Publication and ownership

The logging service installs a static backend, formats a bounded 256-byte
UTF-8 line, replaces embedded line breaks and NULs with spaces, and maps the
Rust level to the standard Unix priority. The OS adapter makes one synchronous
`libc::syslog(priority, "%.*s", length, bytes)` call. The fixed format treats
percent signs in the message as text. Oversized or NUL-containing input at the
OS boundary returns `InvalidInput` before the native call. Native syslog
returns no delivery status. Native filtering, retention and transport loss
remain operating-system behavior.

Initialization admits one installer, returns `WouldBlock` for an overlapping
installation, and rejects a foreign logger on a selected system logging path.
A successful initializer is reusable across flat NuttX builtin invocations;
there is no task-owned callback, logger allocation, Rust queue or log worker.
Level changes reuse the installed logger. Native RAMLOG initialization writes
a startup message during setup, subject to the native priority mask.

## Native NuttX retrieval

`logging::open_system_log()` acquires one nonblocking `std::io::Read` reader
of the native `CONFIG_SYSLOG_DEVPATH` endpoint. Non-NuttX providers return
`Unsupported`. An invalid selected NuttX configuration returns `InvalidInput`.
A second reader returns `AlreadyExists`; failed opens release admission.
The `File` closes before another reader can acquire it.

Each read copies at most 96 bytes. An empty destination returns zero; a native
empty-stream zero becomes `WouldBlock`. Other native errors propagate without
retries. Retain the reader across connections and let the existing
communications owner decide when it can admit a chunk. RAMLOG overwrites old
bytes and does not provide an exact loss count. A chunk may start or end in the
middle of a message or UTF-8 sequence. The protocol reports native loss as
unknown. Linux applications can consume their OS-managed journal independently.

The selected NuttX configuration uses flat builds, RAMLOG, nonblocking reads,
one static syslog channel, 4,104 allocated bytes (8-byte native header plus
4,096-byte payload), and a 384-byte native formatter buffer. A power-of-two
payload preserves modulo addressing at the native counter wrap. The formatter
buffer permits a bounded Rust message with ordinary native prefixes to fit in
one ring write. Native long messages can still split and interleave. Admission
rejects alternate console/file/stream/remote channels and dynamic channel
registration; the ordinary console remains independent. Build support validates
the effective target configuration and supplies the actual device path.

For embedded diagnostic logging, pass arguments directly to `log` macros.
Preformatting with `format!` or building a `String` allocates before the logger
sees the record. Primitive integer formatting has low measured overhead. Rust floating-point
formatting with explicit precision can require several kilobytes of task
stack, even for one short record. Where the measurement range and precision are
known, the existing [`text::FixedDecimal`](../../shared/text/src/lib.rs) display type uses bounded fixed-point
formatting (zero through seven fractional places). For example, Motion Tracker
uses it for navigation diagnostics.

```rust
use text::FixedDecimal;
log::info!("samples={samples} acceleration={:.3}", FixedDecimal(f64::from(acceleration)));
```

This type requires the scaled rounded magnitude to fit in `u64`. Use ordinary
floating point formatting where its wider range or precision is required and
qualify the calling task's stack. High-rate sensor data belongs in the existing
binary telemetry path. The native formatting comparison is in the
[qualification report](../../tests/nuttx-std/syslog/README.md).


### Embedded allocation and formatting contract

The qualified NuttX logger installs a static backend and formats directly into
its fixed line buffer. The Rust `log` macros construct borrowed formatting
arguments. For literals, primitive integers, borrowed strings and bounded
`FixedDecimal` values, the fixture checks first use and repeated publication
through the native RAMLOG backend. The native allocation profile additionally
counts allocation requests on each system heap, including failed and temporary
requests. A deliberate direct C allocation and a kernel allocation establish
that the counters are active before measurements begin. Timing uses a separate
ordinary firmware build. See the [physical CoreS3 procedure](../../tests/nuttx-std/syslog/README.md#physical-cores3).

Argument evaluation and user-defined `Display` and `Debug` run arbitrary Rust
code. Keep their execution within the calling task's resource budget. A
standard `log::info!` invocation cannot itself impose a no-allocation effect on
that code. If an operation needs a compile-time restricted input contract, its
arguments must be restricted to known bounded value types. A native allocation
counter in qualification builds catches regressions in exercised paths without
adding per-allocator checks to the deployed firmware.

Core floating-point formatting is a separate optimization boundary. A future
NuttX-specific fast path for common fixed precision could allow ordinary
`{:.3}` and `{:.7}` calls to use small integer conversion storage. It must
preserve the standard formatter's rounding, special values, signs, width and
padding, with the full-range formatter available for other values. The build
uses private target SDK sources, so a verified change can be scoped to NuttX
without changing desktop toolchains. The bounded `FixedDecimal` contract
remains useful for work whose stack budget excludes that fallback. Keep
application-side explicit bounded formatting until target parity, linked size
and physical stack and timing are qualified.

The native formatter's buffer is on the calling task's stack. The ring is
static; opening a reader allocates native descriptor and reader state. Linux
and macOS system logging may involve libc or daemon I/O, and the NuttX formatter
has a different cost from a raw ring write. Ordinary log calls are task-context
operations. Panic, OOM and ISR reporting have independent qualification.

## Verification

The host [syslog test](../../tests/host/test_syslog_output.py) substitutes only
the native variadic call and exercises the actual shared publisher, priority
mapping, bounded formatting, reader admission, logger restart, foreign logger
rejection and allocation controls. The [RAMLOG test](../../tests/host/test_ramlog_buffer.py)
executes the pinned native ring for wrap, overwrite and reader/writer contention.
The [NuttX syslog measurement](../../tests/nuttx-std/syslog/README.md) compares
publication costs and exercises concurrent messages using the complete native
formatter and ring. The existing ESP32-S3 QEMU tracker test verifies native and
Rust log delivery over TLS with PPP recovery. Host results and emulation are
separate from physical CoreS3 timing and stack measurements.
