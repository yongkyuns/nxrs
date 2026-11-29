# Diagnostic logging

This service owns the diagnostic facade, fixed-record compact retention, and
bounded file archival. It starts no worker for compact logging. Motion Tracker
selects its output at the application boundary; its existing communications
owner supplies collector progress.

## Default text output

With no features, `logging::{trace!, debug!, info!, warn!, error!}` re-export the
`log` macros. `install(level, callback)` installs the existing bounded UTF-8 line
formatter. The callback runs on the logging task. `start_file` and `archive`
retain the existing file-output and rotation contracts.

Motion Tracker's default selects INFO through ERROR and writes the existing
text diagnostics to stderr. Its optional compact format leaves that default
selection available. Navigation's optional `probe` diagnostic expands at its
observation owner, preserving the `navigation::observations` text target.

## Compact output

The additive `compact` feature selects defmt 1.2 typed encoding. Use positional
arguments that implement `defmt::Format`:

```rust,ignore
logging::info!("sequence={} retries={}", sequence, retries);
logging::warn!("sensor failed: {:?}", error);
```

The owning HALs expose optional `defmt` implementations for the error/status
types used by Motion Tracker. Defmt does not support captured arguments in these
macros. `logging::display(&error)` and `logging::debug(&error)` are explicit
adapters for opaque standard-library values. They retain target-side formatting
and the wrapped formatter's allocation/execution behavior. They preserve
diagnostics rather than pretending that `log::Record::args()` is typed binary
data. Defmt's outer `{:?}` hint quotes an adapter's rendered string.

The target build must explicitly select `DEFMT_LOG=info` for the pilot; upstream's
default would otherwise omit INFO and WARN records. Backend selection is
process-wide: a linked image has one defmt logger. Build the product through its
`compact-logs` feature and the qualified helper described below.

### Retention and ownership

| Resource | Bound and owner |
| --- | --- |
| Encoded record staging | 256 bytes, including rzCOBS framing; logger owns it |
| Retained record ring | 1,024 bytes, including two length bytes per record |
| Drained batch | At most 256 encoded bytes and 16 complete records; consumer owns it |
| Collector wire frame | 768 bytes; existing telemetry publication owns it |
| New workers | None |

Producers acquire a standard task-context mutex, encode one complete record,
then append it if it fits. A full store or oversized record drops the entire
new record and saturating-increments the producer's cumulative loss count.
Existing queued records remain intact. A disconnected or absent consumer cannot
grow storage and cannot cause a producer to wait for transport capacity.

`compact::try_drain(&mut batch)` uses `try_lock`. If busy, it returns false and
leaves the caller's batch unchanged. On success it replaces the batch with the
oldest complete records that fit and a snapshot of the producer loss count.
An empty batch can still carry changed loss information. There is one intended
destructive consumer. All wire encoding and network I/O happen after the lock
has been released.

The logger is for ordinary task context. It does not support interrupt, signal,
or allocator callbacks. A custom formatter executes while the producer owns
the mutex and must not block, perform I/O, panic, or recursively log. Reentrant
acquisition panics before trying to reacquire the mutex. These are execution
constraints, not claims of bounded scheduling latency or physical timing.

### Initialization and memory

`compact::initialize()` initializes the standard mutex and calling task's TLS.
It preserves queued records and counters. New logging tasks still need their
own first-use TLS initialization. The pinned NuttX target uses OS-backed TLS;
its `System.alloc` calls bypass a Rust global allocator probe.

The qualified Xtensa layout has 1,320 bytes of static store/encoder/mutex state
and eight bytes of static TLS-key state. The native mutex requests 48 heap bytes
once; each initialized logging task requests 12 bytes for its TLS value, freed
at task exit. Allocator overhead and rounding are additional. The target batch
object is 304 bytes. No new task stack is reserved; the communications owner's
existing 23 KiB stack now also carries the enlarged collector state and bounded
encoding scratch. On the measured CoreS3 build, `Reports` grows from 560 to
1,240 bytes and the linked `communications::serve` entry reserves 10,192 bytes,
up from 7,040 bytes. The latter includes compiler-generated scratch and is not
the complete call-chain stack requirement. These layout/source-accounting
figures do not establish a measured peak-stack or total-native-heap guarantee.

The host qualification records zero Rust allocator calls for its typed and
tested `io::Error` logging windows after initialization. That result excludes
thread creation, decoding, target-native allocation and arbitrary custom
formatter behavior.

## Transport and decoding

Compact records are a syslog-style binary stream kept separate from native C
syslog text. This implementation does not call printf-style `syslog` or reuse
RAMLOG's byte-overwrite semantics for whole-record retention. It adds no native
ABI adapter to the portable service.

Telemetry's optional `logs` feature owns the collector envelope and partial
write lifecycle. A due summary wins admission; logs get at most one drain
attempt per summary interval. The loss count combines producer rejections with
records retired from interrupted collector publications. Write/flush completion
does not assert collector acknowledgment, and an interrupted flush can leave
delivery uncertain. See [the telemetry contract](../telemetry/README.md).

Each log envelope includes the SHA-256 identity of the exact linked defmt
dictionary. The final ELF retains that dictionary and the identity in
nonallocated sections. The host tool recomputes the digest before decoding,
rejects a mismatched capture, checks complete record boundaries and rejects
extra payload bytes. The dictionary digest identifies decoding compatibility;
the separately retained ELF and image hashes identify the complete build.

Use [the pilot build and qualification guide](../../tests/logging-pilot/README.md).
The helper drives normal `cargo nxrs build` twice, first to establish the final
dictionary addresses, then to embed and verify its digest. A preliminary image
with a zero identity is rejected by the host decoder and is not a deployable
pilot result.
