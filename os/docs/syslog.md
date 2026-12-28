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

### Embedded allocation and formatting

Pass arguments directly to the `log` macros. They construct borrowed formatting
arguments. Preformatting with `format!` or building a `String` allocates before
the logger sees the record. The logger writes directly into its fixed line
buffer.

The [NuttX core formatting patch](../../upstream/rust-std/README.md#fixed-precision-float-formatting)
optimizes ordinary floating-point formatting with zero through seven decimal
places, when the rounded scaled magnitude fits in `u64`. It preserves standard
rounding, special values, signs, width and padding. Motion Tracker's fusion
logs use this path with standard Rust syntax.

```rust
log::info!("samples={samples} acceleration={:.3}", acceleration);
```

Other precision and magnitudes use the full formatter, which requires more
stack. Qualify the complete calling task for that case. `FixedDecimal` remains
available for callers that require its explicit numeric range limit. Desktop
Rust keeps its normal formatter.

User-defined `Display` and `Debug` and argument evaluation can run arbitrary
code, including allocations. For allocation-free operation, pass bounded
values and borrowed strings and qualify custom formatters. The native heap
request and Rust allocator probes check initialization, first use and repeated
publication, including temporary and failed allocation attempts. They are
enabled only for qualification. See the [physical CoreS3 benchmark](../../tests/nuttx-std/syslog/README.md#physical-cores3).

### Text over the network

Format text on the calling task with `log::info!` and borrowed strings.
Use the existing bounded byte buffer and native RAMLOG retention. The receiver
should join admitted chunks and handle incomplete UTF-8 and unknown native
overwrite loss. Keep high-rate measurements in the typed sensor export
stream so diagnostics cannot displace sensor samples.

The current versioned JSON syslog frame uses hexadecimal to preserve arbitrary
native bytes. A full 96-byte chunk occupies 245–264 bytes before transport
framing, depending on the sequence number. Base64 would reduce that to
181–200 bytes. For a future negotiated binary telemetry frame use the existing
bounded Protobuf codecs and a `bytes` field for the RAMLOG payload, with the
sequence and explicit unknown-loss semantics. A 96-byte payload plus a
variable-length sequence and length framing would occupy about 101–112 bytes,
depending on the envelope. This saves airtime without allocating, compressing
or changing the rendered text. Keep the current JSON contract until both
ends admit the binary version, and retain the existing communications owner
and bounded read/admission policy.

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
