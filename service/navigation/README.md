# Navigation service

How can an application acquire navigation observations, estimate its motion and
export measurements without duplicating acquisition or network workers?
`nxrs-navigation-services` (Rust crate `navigation`) provides independent
navigation observations, sensor fusion and optional navigation telemetry.

- `navigation::observations` composes the existing IMU and GNSS publishers and
  readers. It preserves raw measurements, receipt timestamps and terminal faults.
- The default `fusion` feature provides the estimator and its existing ordered
  fusion worker. It receives typed sensor events directly from the acquisition
  HALs. Consumers can still use the synchronous estimator independently.
- `navigation::telemetry` owns the navigation wire format and bounded capture
  through the additive `telemetry` feature. `ble` enables the paired protocol. An observations or telemetry-only consumer can disable
  the default `fusion` feature and omit the numerical dependencies.

Applications select devices, inject event destinations, and own product policy,
network selection, retry and scheduling. Generic report delivery belongs to
[telemetry](../telemetry/README.md), authenticated links and phone byte relay to
[connectivity](../connectivity/README.md), and diagnostic encoding to
[logging](../logging/src/wire.rs). Motion Tracker connects these modules in its
[communications module](../../app/motion-tracker/src/communications.rs).

## Navigation telemetry

The navigation telemetry protocol has two IMU channels and one GNSS channel.
Those are protocol slots, independent of a board or concrete sensor model.
Acquisition capabilities supply normalized measurements and source identities.
`Snapshot::from` accepts raw observation snapshots with one or two IMUs.
Independent IMU and GNSS readers supply the measurements; no estimator or
numerical library is required. A one-IMU
producer keeps its natural `ObservationReader<1>`; conversion fills the second
wire slot with `Waiting`. Absent GNSS also becomes `Waiting`, without coordinates.
No source is truncated. The five export versions and existing browser/collector
formats retain their byte layout and source identifiers. More sources require a
deliberate protocol extension.

The optional BLE `position` object carries the aligned estimator position,
its microsecond timestamp and selected IMU. Its `heading_deg` value is the
vehicle's forward heading clockwise from north, rounded to 0–359 degrees.
Heading is omitted when the forward direction is unqualified or when the
existing 768-byte summary has insufficient room. The position and existing
map/diagnostic fields retain priority. It does not extend the binary sensor
export or the collector packet.

## Choose delivery operations

The `telemetry` feature exposes `wire`, `export`, `Capture`,
`Snapshot`, `ClockAnchor` and `collector::Reports`. The [generic telemetry service](../telemetry/README.md) owns the bounded publisher and report scheduling. They compile
without BLE, TLS, cellular or execution runtimes. The portable map codec remains
a dependency because the public wire APIs use `maps::Key`.

| Feature | Additional API | Resources supplied by the caller |
| --- | --- | --- |
| `ble` | `radio::Output` | BLE listener, TLS identity, capture and service turns |
| Generic `telemetry/collector-tls` | `telemetry::collector::Upload` | Connected TCP socket, certificate pin, TLS identity and service turns |
| `probe` | Capture diagnostics | Explicit qualification controls |

The paired protocol and generic TLS collector are independently selectable. `probe` is for
diagnostics; normal consumers do not need it. Neither transport operation opens
a modem, selects a route or creates a worker. `radio::pair` is a convenience for
opening the caller-configured BLE services through the
[connectivity service](../connectivity/README.md). `radio::Output::start` accepts
an existing listener.
Both return `connectivity::ble::PairingError`, preserving the cause of a BLE-open or TLS
pairing-key failure without a diagnostic string or boxed I/O error. Callers can
match the variants directly; display keeps the `BLE: ...` and `Pairing key: ...`
prefixes.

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
(`telemetry::collector::MAX_REPORT_INTERVAL`); construction also rejects an unrepresentable
deadline. The first report is due immediately, and missed intervals do not
accumulate a burst.

A partial or failed report spends its interval. After a write error, discard
that stream and call `reset_stream` before supplying its replacement. The next
stream starts a complete frame when the retained allowance permits it; an old
frame's suffix is never replayed. `next_report` gives the next sampling deadline,
while `in_flight` tells the caller whether pending bytes or a flush need earlier
service. A frame times out after three seconds.

`telemetry::collector::Upload::open` takes a caller-connected TCP socket, a certificate pin
and a TLS identity. Address selection and dialing belong to the caller. Keep
`Reports` across connection replacement to preserve the allowance.
`Upload::open` and `Upload::service` return `telemetry::collector::UploadError`: `Tls`
retains the exact `tls::Error`, and `Io` owns the original stream/publication
`io::Error`, preserving its kind, native code and custom source chain. Wrapping
these failures does not create a string or allocate another error. Display
keeps the `collector TLS: ...` diagnostic prefix; formatting an arbitrary
wrapped I/O error retains that formatter's own behavior. TLS causes expose only
the detail supplied by the HAL; this wrapper does not recover native codes that
the HAL already discarded. All errors still require discarding the upload and
resetting `Reports` before reconnecting under the caller's retry policy.

The BLE operation instead accepts summaries through `radio::Output::offer`;
the application requests their cadence. During sensor export, ordinary summaries
are admitted at most once per second. Complete sensor batches can defer an
ordinary summary for one further second. An overdue summary waits in the
existing publisher until the current export frame finishes and is sent before
the next batch. An explicit map request can still advertise its key immediately.
`offer` reports whether the snapshot was accepted and calls its snapshot closure
only after admission. The protocol operation owns export batching and session
deadlines. A pending export request or an idle map or relay
receive can defer a TLS read when TLS is waiting for input and the live BLE
queue is empty. Ingress readiness and the existing retry deadline resume reads.
An owner that services readiness promptly and reschedules newly queued work
can use `next_recording_service` to avoid idle polls during export and while
the authenticated notification stream waits for its first request. The owner
continues to schedule dashboard summaries. Pending transport work retains its
retry deadline.

### Packet-aware sensor export

Timed exports (versions 3 and 4) use the BLE listener's reported usable
notification payload to plan sensor batches. The plan considers source rates,
lossless IMU counts and TLS record overhead (29 bytes). The owner reserves
29 bytes for a position frame when one is due, limits the encoded bytes to
the chosen packet budget and uses the existing partial-batch deadline of at
most 75 ms. A full backlog uses the original larger batch to amortize headers
and catch up efficiently. Up to 16 scalar slots can be admitted per batch. Older exports and links without a useful
reported capacity keep their original batching policy.

The encoder uses the actual record length, including full headers and float
fallbacks. A record that would cross the budget remains in its pool slot with
its admission credit. A GNSS fix retains its existing two-slot representation
and is emitted whole. A first record can exceed the budget so a narrow link
always makes progress. Transport retries retain the immutable frame and the
existing ordered byte stream. A capacity change updates the next batch plan
without replacing a partial write. There are no additional worker threads,
queues or retained payload buffers.

A matched 20-second ESP32-S3 QEMU coexistence comparison used the 251-byte
controller ACL payload, negotiated ATT MTU 247, version 4 sensor export,
position updates and the same two-notification loss control. Both builds
received 100 Hz from each IMU, 2 Hz GNSS and 200 position frames, with zero
sequence gaps. Counts include transmitted retries and other traffic on the
export characteristic, normalized to 202 sensor readings.

| Metric | Standard batches | Packet-aware batches |
| --- | ---: | ---: |
| Notifications per 202 readings | 30.05 | 22.55 |
| Ciphertext bytes per 202 readings | 4,742 | 5,124 |
| Mean ciphertext bytes per notification (240 maximum) | 158 | 227 |

The smaller batches transmit 25% fewer notifications. They increase
ciphertext by 8% because each batch repeats TLS and sensor headers. The larger
backlog batch preserves the original byte-efficiency and recovery policy when
traffic accumulates. The matched linked firmware adds 2,976 bytes of flash
text, with identical static SRAM and read-only data. See the
[coexistence fixture](../../tests/nuttx-std/tracker-sim/README.md) for the
commands.

The wide-link 60-second export qualification delivered 7,114 samples per IMU
and 142 GNSS fixes, including a PPP/TLS reconnect, three credit stalls, 12
lost notifications and two lost acknowledgments. All sequences were complete.
Peak capture occupancy was 164 of 982 slots, source lag peaked at 1.2 seconds
and returned to zero. Three checked restart cycles reclaimed both heaps with
unchanged fragmentation and at least 23.5% free communications stack. The
existing 256-byte stack guard fault test also passed. These are single-core
SIL measurements. Physical packet handling, CPU and power savings remain to
be measured.

### Protobuf sensor export

The capability-owned [sensor.proto](proto/sensor.proto) defines the standard
Protobuf `nxrs.telemetry.v1.SensorBatch` message. The firmware encodes it with
micropb 0.8.0. Future applications can generate their own bounded schema-based
protocols with the [same host tool](../../tools/protobuf-codegen/README.md). Use the owning service's schema and generate bindings
with the peer's preferred Protobuf implementation.

Notification summaries advertise `export_version:5`. A peer requests the
Protobuf format with `NXRS 0x05` and may add the existing position (`0x40`)
and syslog (`0x80`) flags. GNSS details are included by default. The existing
four-byte `0xa5 0x05` header and little-endian payload length frame a
standard `SensorBatch` payload (at most 600 bytes). Use the schema to decode
it independently of Rust. The existing v1–v4 requests remain available to clients
that use those formats. Clients prefer `NXRS 0x05` when the tracker advertises `export_version: 5`.
Use `NXRS 0x06` for the same Protobuf batches with the existing phone relay;
the frame version remains 5.

Each frame includes up to two packed IMU blocks, complete GNSS fixes, and an
optional UTC anchor. A block carries the first sequence and timestamp, packed
sequence and time differences, and six values per reading. The float mask
selects either lossless signed counts using the advertised scales or six
original float32s, preserving the source data and sequence wraps. GNSS fields
include optional capture time, altitude, velocity and accuracy. A terminal
batch contains the `overflow` field and the first missing source and sequence.

The two generated IMU blocks use a single fixed workspace reserved before
acquisition when export storage is enabled (at most 2 KiB). A frame retains
at most 16 existing capture slots. Encoded-size admission keeps a record in
its pool slot until its complete message fits. The existing frame buffer,
packet-aware deadline and capture-retirement rules apply. There is no runtime
schema loader, allocation on the encode path, or additional worker.

The schema and adjacent `sensor.toml` belong to this capability. Cargo generates
its encode-only Rust bindings into `OUT_DIR` from these inputs using the
[shared host generator](../../tools/protobuf-codegen/README.md). The pinned
compiler is provided on the host. The independent Protobuf peer checks the
wire contract.

A matched 20-second SIL run on the ESP32-S3 coexistence profile delivered both
100 Hz IMUs, 2 Hz GNSS and the 10 Hz position stream with no missing samples.
The grouped Protobuf messages used 4,473 ciphertext bytes and 21.27
notifications per 202 sensor readings, compared with 5,124 bytes and 22.55
notifications for packet-aware version 4. The additional linked flash text
and read-only data total 4,836 bytes and static RAM is identical. The bounded
workspace increased active PSRAM use by approximately 1,648 bytes. The host
capture allocation test observed zero allocation calls during first use and
steady work, and the workspace was reclaimed on teardown. Its high-dynamic
range and off-grid float workload used 33,274 framed Protobuf export bytes
versus 29,600 version 4 bytes. Link admission must allow for the larger encoded size
of these inputs. The previous wire formats remain available when required
for a narrower bandwidth budget.

The wide-link 60-second version 5 SIL qualification delivered 7,073 samples
per IMU and 141 GNSS fixes with zero sequence gaps through the 4.8–5.5 kB/s
link limit, three credit stalls, 12 dropped notifications, two lost
acknowledgments and a PPP/TLS reconnect. The capture occupied at most 56 of
982 slots and the source lag peaked at 450 ms before recovering to zero.
The legacy reconnection and three checked restart cycles reclaimed the
workspace and both heaps, with stable fragmentation and stack usage. The
existing stack guard test passed.

The two-core CoreS3 with PSRAM and display replayed recorded IMU and GNSS
inputs through the production tracker and automated iPhone recorder. A passing
80-second Protobuf recording contained 7,952 readings per IMU and 160 GNSS fixes,
with zero gaps or interruptions during three WPA2 reconnects. The full fixture
completed 49,503 fusion inputs with zero continuity resets, and BLE capture
peaked at 32 of 978 slots. The internal heap had 148,912 bytes free before
startup and 149,320 bytes free after shutdown. An earlier run reported LCD initialization failure
and a BLE acknowledgment stall after alignment. The capture filled and only
5,213 contiguous samples per IMU reached the recording in 80 seconds. A USB
reset restored the display and the repeat passed on the same firmware. The
cause of the intermittent first-run transport stall remains unconfirmed.
The iPhone recorder now optionally checks counts against elapsed wall time, in
addition to checking sequence continuity and the device's source cadence.


### Gateway log source

`CaptureLog` drains the existing ordered capture pool into generic
`telemetry::logs::Stream`. It publishes bounded `CaptureInfo` metadata (source
rates and counts scales) and the existing `SensorBatch` Protobuf payload without
the BLE framing. Both schemas live in `proto/`. The owner advertises metadata on
a new connection and preserves the bounded capture backlog during a reconnect.
Capture overflow retains the existing terminal gap indication before starting a
new capture epoch. The same pool can serve an authenticated BLE export or the
selected gateway route; simultaneous full-rate destinations would need independent
admission and retention policy.

## Diagnostic byte stream

The same authenticated connections can carry bounded chunks from a caller-owned
system-log reader. `radio::Output::offer_syslog` accepts the current time, a
chunk sequence and a read closure. The collector uses the generic
`Upload::offer_frame` or `Reports::offer_frame` with the selected
`logging::wire` codec as the deferred encoder. A rejected offer does not call the reader.
An admitted offer reads at most 96 bytes once, encodes them into the existing
pending-frame storage and returns `true`. Empty, interrupted and would-block
reads return `false`; another source error is preserved for the owner to handle.

The caller supplies routing and rate policy, offers due summaries first, and
increments its sequence only for accepted chunks. Reports independently rejects
diagnostics while a summary is due. A pending frame prevents another read, so
disconnected or stalled transports cannot consume the system log into an
additional software queue. Diagnostics share the existing frame slot and do not
add a worker or retained buffer. The binary codec uses the same bounded
`micropb` infrastructure as sensor export. Encoding uses a 96-byte input
buffer and the destination’s existing frame capacity.

Binary log frames use tag `0xa8`, version `1`, a two-byte little-endian payload
length and the `LogChunk` message defined in
[`service/logging/proto/log.proto`](../logging/proto/log.proto). The message
contains a required `uint64 sequence`, required `bytes data` (1–96 bytes), and
optional `uint64 lost_bytes`. RAMLOG leaves `lost_bytes` absent. The frame is
9–113 bytes including the header. A full chunk is 104–113 bytes. A receiver
must validate the version, length and required fields before accepting a chunk.

Legacy diagnostic frames are bounded NDJSON objects:

```json
{"v":1,"kind":"syslog","seq":7,"lost":null,"hex":"00ff0ac3"}
```

The hex payload preserves arbitrary bytes, including NUL, newlines, invalid
UTF-8 and partial codepoints. It is a fragment of a best-effort byte stream;
frame boundaries do not identify native log records. `seq` counts admitted
telemetry chunks from that owner, not native messages. `lost: null` means the
source cannot quantify overwritten native bytes. Neither contiguous chunk
sequences nor a successful TLS write prove complete retained history. If the
owner changes routes, each destination receives only the chunks routed to it.

The maximum chunk with a 64-bit sequence fits the existing 288-byte collector
frame. Partial writes keep the same bytes until completion, with a three-second
deadline. A due summary waits only for that already started frame; no new
diagnostic can enter ahead of it. A failure retires the stream and its partial
frame; the replacement never receives the old suffix. This bounds stored work,
not the native transport's worst-case execution time.

BLE diagnostics require explicit negotiation. Export summaries advertise
`"syslog_version":1` when that optional field fits the existing 768-byte frame;
an otherwise full summary keeps its original payload and omits the advertisement.
A compatible client sets bit `0x80` in the final byte of
the existing five-byte `NXRS` request. For example, `NXRS 0x83` requests timed
sensor batches plus syslog. This flag is independent of the sensor-batch version.
Requests 1, 2 and 3 retain their original behavior, and polling/dashboard-only peers
receive no diagnostic frames. A new client sets the flag only after seeing the
advertisement, so it also works with older firmware.
When a summary also advertises `"syslog_protobuf":1`, select request base `7`
(or `8` with phone relay), with the `0x80` flag set, to receive the existing
version-5 sensor batches plus Protobuf logs. The position and temperature flags
still apply. IP collectors explicitly opt in with `--collector-log-format protobuf`.
The stream is mixed JSON summaries and length-framed Protobuf logs; decode by
the leading byte. Generate a peer decoder from the schema using the normal
Protobuf compiler.

Notification summaries with `"export_version"` of at least 4 support full GNSS
capture. Set request bit `0x20` on timed export (request 3, or 4 with relay)
to receive version 4 frames. The IMU records and overflow notification keep
their version 3 layout. Each GNSS record keeps its 20-byte latitude, longitude
and speed payload and adds 36 bytes:

- A little-endian `u32` with the microsecond remainder (bits 0–9), capture-time
  flag (10), altitude and velocity availability (11–12), and accuracy
  availability (13–15, horizontal, vertical and speed).
- Ellipsoid height in metres (`f64`), north/east/down velocity in m/s
  (three `f32`), and horizontal/vertical position and speed accuracy estimates
  (three `f32`).

Absent fields have clear flags and zero payload bytes. The iPhone archive omits
absent fields and preserves the GNSS capture epoch in microseconds. A GNSS fix
uses two existing capture slots in version 4 and Protobuf sessions. The receiver
accuracy estimates and NED velocity are the same inputs consumed by navigation.
No per-axis velocity covariance is available from this receiver.

On notification connections, negotiated navigation updates use
`position_version:1` and request bit `0x40`. The polling browser connection
retains its existing `position_stream:10` JSON subscription.
The first notification dashboard advertises support before optional pose
metadata. A 29-byte little-endian frame follows an admitted sensor batch at
up to 10 Hz. It contains tag `0xa7`, version `1`, one-byte IMU number,
`u64` capture microseconds, two `f64` geodetic coordinates, and `u16` heading
in degrees (`65535` means unavailable). IMU zero and zero remaining bytes
indicate an unavailable position. Legacy clients continue receiving positions
in the ordinary summary.

The telemetry owner appends the frame to the existing immutable sensor batch,
using 29 additional retained bytes and one cadence deadline. It samples only
when a batch has been admitted. If transport stalls, no positions queue up
behind the sensor data. The next admitted batch takes the current qualified
estimate. The additional plaintext allowance is at most 290 bytes/s, without
starting a separate TLS write or reserving another worker or capture queue.

When the dashboard advertises `temperature_version:1`, a timed or Protobuf
export client can set request bit `0x10`. In v3/v4, tags 4 and 5 carry primary
and secondary die temperature, with an independent sequence, the shared
monotonic millisecond epoch and UTC offset, Celsius f32 and a u32 sub-millisecond
remainder (0–999 µs). The canonical NaN denotes a failed read. In v5, repeated
`Temperature` messages carry the IMU number, independent sequence, exact
monotonic microseconds and optional Celsius value (absent on failure). The
batch clock supplies UTC in both formats. The record
uses the existing exclusive IMU capture publisher and pool; admission reserves
one extra record per second per configured temperature-capable IMU. Older clients never receive
temperature tags. On native CoreS3 profiles verify the matched firmware footprint
and continuous motion delivery before deployment.

Collector readers dispatch binary `0xa8` frames and legacy `kind:"syslog"`
separately from `kind:"summary"`. The physical bench collector validates both
formats and retains the same raw bytes as hex in its capture. The iOS client decodes negotiated chunks without refreshing sensor
freshness or changing sensor data. While a recording is active, its existing
bounded archive writer saves `type: "syslog"` rows with `chunk_sequence`, `hex`
and `native_loss: "unknown"`. The recording's completeness field describes
sensor capture; it does not claim complete native logs. If its archive queue
is full, a diagnostic chunk is dropped without ending sensor recording. Chunk
sequence gaps can therefore also reflect client admission or route changes;
they do not quantify native overwrites. The legacy browser
dashboard does not request syslog.

Diagnostic frames share BLE bandwidth and service turns with sensor export.
The owner services export before offering a diagnostic. A pending frame or a
complete sensor batch prevents diagnostic admission. Once admitted, a small
diagnostic frame must finish before another frame can enter the ordered byte stream. Motion Tracker
limits attempts to ten chunks per second; this is a work and bandwidth bound,
not a guarantee of lossless capture on an arbitrarily slow link. Physical
throughput and capture headroom under simultaneous logging remain target
qualification requirements.

Focused host tests cover arbitrary bytes, admission, summary priority, partial
writes, stream replacement, deadline expiry and legacy request compatibility.
The isolated `syslog_allocation` test checks first and repeated codec,
publication and error cases with the Rust global allocator. It excludes native
RAMLOG/TLS heap activity, scheduling and physical timing.
The dedicated QEMU RAMLOG tracker test verifies binary chunks from the native
ring over authenticated TLS with PPP recovery. The
[CoreS3 log benchmark](../../tests/nuttx-std/syslog/README.md#protobuf-log-stream)
measures device-side timing and allocation independently of the radio link.

## Compact position stream

A legacy read/write GATT client can opt into compact position frames on its
existing authenticated byte stream. A dashboard summary advertising
`"position_stream":10` admits the single input byte `0xa7` between map
responses. The client sends it once per connection. The device then offers
newline-delimited `{"v":1,"kind":"position","position":...}` frames every
100 ms of device time. The position uses the summary's existing coordinates,
epoch and IMU fields, or is `null` when navigation is unavailable.

Frames share the existing 768-byte publisher with summaries. Pending bytes
finish before another frame is admitted; missed position slots are skipped,
and map reads and periodic summaries retain their service turns. A compact
frame that remains incomplete for one second retires the session to avoid
delivering indefinitely stale data. The stream
adds one deadline per paired session and no worker, queue or retained frame
buffer. Notification-based recording and older clients keep their existing
protocol. Physical radio latency and stack high-water for the new opt-in
stream remain to be measured.

## Execution and resource ownership

The generic delivery boundary adds no worker, retained buffer or target
codec dependency. On the matched two-core ESP32-S3 coexistence build, linked
flash text and read-only data grew by 124 bytes (839,147 to 839,271 bytes),
the unpadded image grew by 72 bytes (912,084 to 912,156 bytes), and static RAM
sections stayed identical. The 60-second SIL export and credit-stall test
received 6,997 readings per IMU at 100 Hz and 140 GNSS fixes at 2 Hz with no
sequence gaps, including PPP/TLS reconnection. Three complete restart cycles
reclaimed both heaps, and every measured stack had at least 20.2% free. The
final build repeated full-rate Protobuf export and legacy reconnection over
20 seconds. These are emulator measurements; physical radio qualification of
the refactor has not been repeated.

All delivery operations run synchronously in the caller's owner. The caller
keeps each TLS identity alive until its operations are dropped, chooses wake
deadlines and joins acquisition before retiring its endpoints. Motion Tracker's
[ownership and stack budgets](../../app/motion-tracker/README.md#device-composition)
belong to that product.

The capture pool is sized at startup from the caller’s admitted sensor rates
and stall budget, up to 1,023 slots. It is shared across sources. Each source
preserves its own order; independent sources can interleave. A paused producer cannot
block other sources from consuming remaining capacity. Overflow retains the
first missing identity and closes admission; the owner drains published samples
and reports an incomplete export. The short-batch deadline limits how long a
partially filled batch waits. While complete batches remain queued, the consumer
continues on active transport polls so it can recover after a temporary stall.
Closing capture does not wait for a paused
callback: the owner continues bounded retirement before admitting a new export.

`CaptureBudget` sizes the retained pool from the declared traffic and limits
the requested allocation. The physical capacity stays fixed after startup.
Actual overload still closes export. Pool allocator overhead, clock/wake state, TLS
arenas, map storage and task stacks have separate budgets.

The generic `telemetry::publication::Publisher<Sample, Frame>` preserves partially written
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

Paired notification peers may opt into a relay by requesting `NXRS\x06`
for Protobuf or `NXRS\x04` for the earlier timed format after seeing
`"relay":1` in a summary. Position and diagnostic flags remain independently
negotiable.
The relay carries one ordered stream between the tracker and a phone-approved
IPv4 endpoint while telemetry and map responses retain their framing. Each
frame starts with `A6`, a kind (1 open, 2 data, 3 close), a nonzero big-endian
32-bit stream ID, and a big-endian 16-bit body length. The tracker opens with
four address bytes and a two-byte port. Both ends send 1–512 data bytes per
frame or an empty close. IDs prevent late bytes from entering a later stream.
The caller owns its application deadlines and end-to-end relay authentication.
The current BLE connection identity is available through
`Output::authenticated_peer()`. Retiring or expiring the connection closes
its inner relay and discards unread buffered relay bytes; an ordered peer
CLOSE still permits already received bytes to drain.
