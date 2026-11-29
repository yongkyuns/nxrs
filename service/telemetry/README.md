# Navigation telemetry service

`nxrs-telemetry-service` provides a fixed navigation telemetry protocol, bounded
sensor capture and synchronous delivery operations. Its public Rust crate is
`telemetry`. Applications own observation topology, workers, network selection
and reconnect policy. Motion Tracker composes these operations in its
[communications module](../../app/motion-tracker/src/communications.rs).

The navigation telemetry protocol has two IMU channels and one GNSS channel.
Those are protocol slots, independent of a board or concrete sensor model.
Acquisition capabilities supply normalized measurements and source identities.
`Snapshot::from` accepts navigation snapshots with one or two IMUs. A one-IMU
producer keeps its natural `ObservationReader<1>`; conversion fills the second
wire slot with `Waiting`. Absent GNSS also becomes `Waiting`, without coordinates.
No source is truncated. The three export versions and existing browser/collector
formats retain their byte layout and source identifiers. More sources require a
deliberate protocol extension.

## Choose delivery operations

The default feature set is empty. Core APIs include `wire`, `export`, `Capture`,
`Snapshot`, `ClockAnchor`, `publication` and `collector::Reports`. They compile
without BLE, TLS, cellular or execution runtimes. The portable map codec remains
a dependency because the public wire APIs use `maps::Key`.

| Feature | Additional API | Resources supplied by the caller |
| --- | --- | --- |
| `ble` | `radio::Output`, `BleServices`, `BleStatus`, `BleView` | BLE listener, TLS identity, capture and service turns |
| `collector-tls` | `collector::Upload` | Connected TCP socket, certificate pin, TLS identity and service turns |
| `logs` | `wire::logs`, collector `service_with_logs` | Exact firmware dictionary identity and bounded compact logger batches |
| `probe` | Capture diagnostics | Explicit qualification controls |

`ble`, `collector-tls` and `logs` are independent software features. `logs`
enables the compact logger; ordinary BLE/TLS builds retain the text logger.
`probe` is for
diagnostics; normal consumers do not need it. Neither transport operation opens
a modem, selects a route or creates a worker. `radio::pair` is a convenience for
opening the caller-configured BLE services; `radio::Output::start` accepts an
existing listener.

## Compose a service

Before starting acquisition, construct `Capture` from `CaptureConfig`. Supply the
resolved IMU rates, expected GNSS rate, lossless-count scales when available,
the time and burst that the pool must cover, and the requested-memory ceiling.
`reserve_export: false` keeps clock/fault publication without allocating the
full-rate export pool. The application decides whether later pairing requires a
reserved pool.

The constructor returns one exclusive consumer and three exclusive callback
publishers in IMU 0, IMU 1, GNSS order. Connect configured sources directly to
their acquisition callbacks. Keep the consumer in the owner that drains export.
Encoding snapshots or sending summaries does not require a capture pool.

For summaries, construct `collector::Reports` with a report interval and the
current `Instant`. Call `service` with a nonblocking `Write` implementation,
the current time and a closure that produces a `Snapshot`. It samples only when
a new report is due and performs at most one write and one flush per call.
Intervals must be greater than zero and no longer than one day
(`collector::MAX_REPORT_INTERVAL`); construction also rejects an unrepresentable
deadline. The first report is due immediately, and missed intervals do not
accumulate a burst.

A partial or failed report spends its interval. After a write error, discard
that stream and call `reset_stream` before supplying its replacement. The next
stream starts a complete frame when the retained allowance permits it; an old
frame's suffix is never replayed. `next_report` gives the next sampling deadline,
while `in_flight` tells the caller whether pending bytes or a flush need earlier
service. A frame times out after three seconds.

`collector::Upload::open` takes a caller-connected TCP socket, a certificate pin
and a TLS identity. Address selection and dialing belong to the caller. Keep
`Reports` across connection replacement to preserve the allowance.
The BLE operation instead accepts summaries through `radio::Output::offer`;
the application decides their cadence. `offer` reports whether the snapshot
was accepted and calls its snapshot closure only after queue admission, without
replacing pending frame bytes. BLE export batching and
session deadlines remain part of the protocol operation; there is no hidden
BLE summary timer.

### Compact logs on the collector stream

With `logs`, `Reports::service_with_logs` accepts the summary closure, the exact
32-byte firmware dictionary identity, and a closure returning
`Option<logging::compact::Batch>`. `Upload::service_with_logs` exposes the same
operation after TLS readiness. The existing communications owner calls these
operations; they create no worker or separate write state machine.

A due summary takes priority whenever no frame is in flight. Logs get at most
one drain attempt per summary interval; a busy or empty producer store spends
that allowance too, and missed intervals do not accumulate a burst. The caller
can return `None` when the store is busy. A batch is at most 256 encoded bytes
and 16 complete records. It is copied from the producer store before encoding
or I/O, so the producer lock is never held across transport work. A stream owns
one frame through its final flush; log bytes and summary bytes cannot interleave.
Each service call still performs at most one write and one flush. An in-flight
log frame can delay a due summary until completion or its three-second timeout.

Log frames use the same newline-delimited JSON stream as the unchanged v1
summary. Their schema is:

```json
{"v":1,"kind":"logs","encoding":"defmt-rzcobs","firmware":"<64 lowercase hex digits>","dropped":0,"lengths":[2,3],"data":"010200ff00"}
```

`data` is lowercase hexadecimal. Each positive entry in `lengths` gives the
byte length of one complete defmt RZCOBS record, in order; their sum equals the
decoded payload size. `wire::logs::frame` rejects oversized payloads, too many
records, zero lengths and inconsistent boundaries. An empty batch is valid for
a loss update. The dictionary identity must identify the exact firmware
dictionary; a Git revision cannot establish decoding compatibility. The host
must use that matching archived ELF/dictionary before decoding these bytes.
Native NuttX text syslog remains a separate format; these bytes must not be
passed to a text logger or a byte-overwriting text ring.

`dropped` is a saturating cumulative count: producer rejections plus records
whose collector frame was retired before write/flush completion. Producer counts
last for the boot; transport counts last for the retained `Reports` owner.
Firmware identity is not a boot/session identity. After a failed
stream is discarded, `reset_stream` counts that batch once, drops it completely
and preserves both publication cadences. It never replays a prefix or suffix on
the replacement stream. A later batch carries the accumulated count; an empty
batch sends only a changed count. `discarded_logs` exposes the transport portion
for qualification and shutdown accounting. Completion is a successful local
write/flush, not a collector acknowledgment; a frame whose final flush failed
may already have reached the peer. This pilot does not promise reliable delivery.

The shared publisher retains one tagged sample and one tagged encoded frame;
the log frame has a fixed 768-byte capacity (739 bytes for 256 payload bytes,
16 equal-sized records and the largest drop count). There is no allocation in
encoding or publication. These inline buffers, the logger's separate fixed
store, TLS storage and caller stack need distinct footprint accounting. Hex
uses two characters per payload byte and avoids another codec dependency.
The collector emits no diagnostics while encoding, draining or handling its
write failures. Existing TLS/BLE diagnostics use the central logger; an opaque
`io::Error` explicitly uses `logging::display`, so that diagnostic path retains
Rust formatting and must be included in the whole-product size comparison.

## Execution and resource ownership

All delivery operations run synchronously in the caller's owner. The caller
keeps each TLS identity alive until its operations are dropped, chooses wake
deadlines and joins acquisition before retiring its endpoints. Motion Tracker's
[ownership and stack budgets](../../app/motion-tracker/README.md#device-composition)
belong to that product.

The fixed 512-slot capture pool is shared across sources. Each source preserves
its own order; independent sources can interleave. A paused producer cannot
block other sources from consuming remaining capacity. Overflow retains the
first missing identity and closes admission; the owner drains published samples
and reports an incomplete export. Closing capture does not wait for a paused
callback: the owner continues bounded retirement before admitting a new export.

`CaptureBudget` validates expected traffic and limits the requested allocation;
it does not change physical pool capacity or discover hardware rates. Actual
overload still closes export. Pool allocator overhead, clock/wake state, TLS
arenas, map storage and task stacks have separate budgets.

The generic `publication::Publisher<Sample, Frame>` preserves partially written
frames and coalesces only waiting samples. It retains one frame and one waiting
sample, without creating an execution owner.

## Protocol-only callers

Callers can encode snapshots, drain capture or drive `collector::Reports`
directly. `ClockAnchor::new` rejects an unrepresentable mapping;
`utc_ms` rejects observations earlier than the anchor or arithmetic overflow.
Map wire types and viewport/cache state are owned by `nxrs-map-service`.

The public integration tests use an actual one-IMU observation reader and check
the stable export/JSON contract, partial writes, flush backpressure, failed
stream replacement and report cadence. The
[independent consumer](../../tests/host/fixtures/telemetry-consumer/README.md)
uses renamed dependencies and its own lockfile with default features disabled.
Its host check exercises a caller-owned stream and rejects compiled BLE,
cellular, TLS or execution runtimes. These checks establish public composition
and stream behavior. Native mutex/atomic progress, NuttX ABI, target stack
headroom, firmware footprint and physical throughput remain separate
qualification gates.

The optional compact collector integration witness also uses the real compact
producer to check record boundaries, admission without data, partial writes,
write and flush backpressure, timeouts, reconnect loss, idempotent reset and
summary priority between log batches. Pure wire tests cover the maximum sizes
and reject malformed boundaries. Compact tests require the host defmt linker
setup and `DEFMT_LOG=info`, just like the compact producer qualification; the
default telemetry tests and independent consumer need neither.
