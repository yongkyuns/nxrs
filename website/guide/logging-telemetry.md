# Logging and telemetry

How can a sensor, controller, or other capability record its data without knowing
which network or storage device a product uses? NXRS provides two ways to publish
logs. Use the Rust `log` facade or native `syslog()` for diagnostic messages, and
publish typed values through a telemetry sink for structured data such as measurements.
Protocol Buffers (Protobuf) encodes these records using a versioned schema.
The application chooses where those records should go and connects the endpoints
during initialization.

This guide builds on [Services and concurrency](services.md) and
[Networking and storage](io.md). The unified Protobuf and syslog stream is implemented
for Motion Tracker's selected gateway route. Other applications can reuse the same
telemetry interfaces with their own record schemas, rate limits and routes.

## Connect the log producers at startup

A capability needs a narrow destination interface for its structured records.
The generic `telemetry::logs::Sink<T>` trait accepts a typed value of `T`. The
capability owns the record type and its versioned Protobuf schema. The application
selects a sink and arranges for the communications owner to consume its records.

<figure class="architecture-art architecture-art--compact">
  <img class="theme-light" src="../../docs/assets/nxrs-log-composition.svg" alt="The application selects sources, rates and routes and constructs a bounded endpoint pair. The producer handle moves into the capability and the consumer handle moves into communications." loading="lazy">
  <img class="theme-dark" src="../../docs/assets/nxrs-log-composition-dark.svg" alt="The application selects sources, rates and routes and constructs a bounded endpoint pair. The producer handle moves into the capability and the consumer handle moves into communications." loading="lazy">
  <figcaption>Handle ownership during startup for an ordinary typed inbox. The high-rate capture pool follows the same producer and consumer pattern. <a href="../../docs/assets/nxrs-log-composition.svg">Open SVG</a>.</figcaption>
</figure>

For ordinary Protobuf records, enable the telemetry crate's `queued-logs` feature.
`telemetry::logs::channel` returns a producer and its consumer, with storage reserved
at construction. The application passes the two endpoints to their respective
owners. The producer calls `record` from task context and wakes the consumer through
the supplied bounded notification. The consumer calls `Source::offer` on its
existing event loop when the selected stream can accept a record.

In this setup excerpt, `Reading` is the capability's record type and `wake_owner`
is the existing consumer's wake callback. Eight slots are reserved for this example.

```rust
let (producer, source) =
    telemetry::logs::channel::<Reading, _>(8, wake_owner);
```

Move `producer` into the capability and `source` into the communications owner.

For example, a capability can expose a typed logging operation like the following
excerpt. Its caller may supply a queued producer, specialized capture endpoint, or
`telemetry::logs::Disabled` when that source is unselected.

```rust
use telemetry::logs::Sink;

fn record_measurement<T>(sink: &mut impl Sink<T>, value: T) {
    sink.record(value);
}
```

Define `telemetry::logs::ProtoLog` for the capability's record type so its encoder
can write into a bounded byte slice. Use the [Protobuf code generator](../../tools/protobuf-codegen/README.md)
with the capability's `.proto` schema and capacity configuration. The producer
publishes the typed value. The consumer invokes the encoder after frame admission.
For high-rate records, use a preallocated capture pool with an explicit overflow
contract, as the navigation capability does.

The application participates in startup, route policy and shutdown. During operation,
the producer and consumer exchange records directly through the configured endpoints.
Neither encoding nor network progress requires another trip through the application's
event loop. See the [typed channel implementation](../../service/telemetry/src/logs/queued.rs)
and [sink contract](../../service/telemetry/src/logs.rs).

## Collect system logs through the operating system

Ordinary diagnostic messages already have an OS-supported publication interface.
Initialize the logging facade once during application startup using
`logging::init(log::LevelFilter::Info)`, then write messages in any Rust module.

```rust
log::info!("acquisition started");
log::warn!("device read timed out");
```

On a NuttX profile with the native system-log binding and RAMLOG enabled,
Rust logging uses `libc::syslog()` and shares the native RAMLOG ring with C code.
Linux and macOS use their system log through the same facade. The unbound provider
uses standard error or an existing embedding logger. The separate file-log adapter
supports bounded local archival where the filesystem is available.

On NuttX, the application opens one reader with `logging::open_system_log()` and
moves it to the existing communications owner. `telemetry::logs::SystemLogs`
applies the configured read cadence. A reader is opened only on a platform that
supplies the operation. Other OS log collection requires its own admitted reader.
The [native system logging reference](../../os/docs/syslog.md) documents the profile,
formatting bounds, native API and platform support.

## Send both log types through telemetry

<figure class="architecture-art architecture-art--compact">
  <img class="theme-light" src="../../docs/assets/nxrs-log-dataflow.svg" alt="A capability publishes typed records into a bounded source, while diagnostic calls write into NuttX RAMLOG. The communications owner drains both into a shared telemetry frame, sends it over an admitted authenticated IP route and the gateway validates and archives the records." loading="lazy">
  <img class="theme-dark" src="../../docs/assets/nxrs-log-dataflow-dark.svg" alt="A capability publishes typed records into a bounded source, while diagnostic calls write into NuttX RAMLOG. The communications owner drains both into a shared telemetry frame, sends it over an admitted authenticated IP route and the gateway validates and archives the records." loading="lazy">
  <figcaption>Runtime delivery on the NuttX gateway log route. Producers run on their existing tasks. The communications owner advances the stream and connection. <a href="../../docs/assets/nxrs-log-dataflow.svg">Open SVG</a>.</figcaption>
</figure>

`telemetry::logs::Stream<N>` owns one bounded frame slot. An idle slot admits a
typed Protobuf record or a raw syslog chunk. The consumer encodes the record or
reads native bytes directly into that slot. A transport that is busy retains the
current frame and leaves unread records with their sources. Connectivity supplies
an eligible IP route, and `telemetry::collector::Upload` advances the authenticated
TLS connection using nonblocking operations on the communications owner's turns.

The envelope identifies the payload type, its schema name for Protobuf, its byte
length, and a shared stream sequence. A gateway can select the appropriate schema
when decoding, or archive the payload as opaque bytes. The same stream handles
capability-defined records without importing their schemas into the telemetry crate.
See the [NXL1 framing contract](../../service/telemetry/README.md#structured-and-system-logs)
and the [gateway archive receiver](../../gateway/README.md#structured-telemetry-archives).

## Select routes, rates and retention

Make the choice for each log source during application composition. The chosen
rate and buffer budget should fit the destination's throughput and the workload's
acceptable loss. Select full-rate capture for sources that require it.

| Source | Typical selection |
| --- | --- |
| System diagnostics | Bounded chunks through any permitted diagnostic route |
| Periodic status | A selected summary cadence using an eligible connection |
| Full-rate measurements | An explicitly selected stream and capture budget |
| Unselected structured source | `logs::Disabled`, with no queued storage |

These are composition choices. Products implement admission and route selection
using the telemetry and connectivity APIs. An application may use a local file
writer with a bounded storage policy, an authenticated remote peer, or both when
its retention and independent delivery budgets support them. Motion Tracker's
current full-rate gateway mode uses one selected capture destination. The existing
BLE and summary collector modes retain their established protocols.

## Bound resources and define loss

Each layer has a distinct capacity and success condition.

| Boundary | Behavior when capacity or progress is exhausted |
| --- | --- |
| Typed inbox | Reject a new record when full and retain the rejection count and fault state |
| High-rate capture pool | Report a terminal overflow gap before starting a new capture epoch |
| Native RAMLOG | Overwrite old bytes when full, with unknown native overwrite loss |
| Telemetry stream | Retain one immutable in-flight frame and retry an incomplete frame from its beginning on a replacement authenticated stream |
| Persistent file journal | Retire the oldest segments when the mounted volume runs low on free space, keeping sequence gaps visible |
| Gateway archive | Validate frame sizes, cap file size and acknowledge synchronized batches |

An accepted record and a successful TLS write establish different milestones.
The persistent protocol acknowledges synchronized batches. A reconnect may replay
the same stream sequence. A long outage may exceed the live capture pool or the
configured file retention budget. Size the pool before acquisition, preserve loss and fault state,
and stop and join the owners before releasing storage.

Use task-context calls for logging and publication. Ordinary log macros format
messages on the caller's stack, including when the destination is a native RAM ring.
Panic, out-of-memory and interrupt reporting have separate execution requirements.

## See the architecture in Motion Tracker

The [Motion Tracker example](motion-tracker.md) uses independent sensor acquisition,
fusion and display paths. During setup, the [application runtime](../../app/motion-tracker/src/runtime.rs)
calls `Capture::new`, moves the three producer endpoints into the two IMU and GNSS
callbacks, and supplies the capture owner and native log reader to
the [communications worker](../../app/motion-tracker/src/communications.rs).
The callbacks publish directly from their acquisition tasks.

With `--collector-logs`, the existing communications worker
exports the sensor capture pool and native system logs over one authenticated IP
stream. The mode starts capture after authentication and reserves one 768-byte
frame for delivery. An ESP32-S3 NuttX QEMU test ran both IMUs at 100 Hz and GNSS at
2 Hz through PPP reconnection with zero sensor sequence gaps after capture began.
The gateway receiver validated and archived both record types.

This qualification covers the single-core RAMLOG QEMU profile without PSRAM.
Physical radio throughput and memory high-water require separate device testing.
The gateway archive tool accepts an already admitted stream, and live device
enrollment and listener integration remain deployment work. Read the
[Motion Tracker gateway log contract](../../app/motion-tracker/README.md#full-rate-gateway-logs)
for the measured footprint and mode configuration.

For a new application, start with the [telemetry service API](../../service/telemetry/README.md)
and [service ownership rules](../../docs/architecture.md#service-boundaries-and-footprint).
Define the record schema, select the producer endpoint and give its consumer to an
existing I/O owner.

## Retain data when a link is unavailable

A configured storage destination can retain the same Protobuf records and native
syslog chunks through network outages. A single filesystem worker writes
small numbered segments and uses the available volume capacity with a small
free-space reserve. Two checksummed index copies allow startup recovery to scan
only the active segment, regardless of the total retained data. The worker
uses standard Rust filesystem operations, checks record integrity, and
synchronizes the active file before making batches available to the communications owner. The gateway
acknowledges a batch after synchronizing it. A lost receipt causes the same batch
to replay on the next authenticated connection. If an outage exceeds the selected
retention, old segments expire and their sequence gaps indicate lost data.

The CoreS3 tracker selects an existing FAT microSD volume by default. Other
platforms can supply a mounted writable directory. Live BLE uses its independent
bounded sensor capture while the file worker operates. See the
[telemetry service](../../service/telemetry/README.md#persistent-logs-and-reconnects)
for the bounded protocol and [Motion Tracker](../../app/motion-tracker/README.md#persistent-logs-on-microsd) for
configuration.
