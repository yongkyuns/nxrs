# Telemetry service

How can an application send its own measurements over a nonblocking stream
without creating another task or an unbounded queue? `nxrs-telemetry-service`
provides bounded typed publication and report scheduling. Its default build
has no dependencies. It uses the caller's existing owner and `std::io::Write`.

- `publication::Publisher<Sample, Frame>` retains one waiting sample and one
  immutable in-flight frame. Newer waiting samples replace older ones. A
  partial write retains its bytes until completion or stream retirement.
- `collector::Reports<Sample>` samples a due report once, using the capability's
  `Report` implementation to encode it. A failed attempt spends its interval;
  missed periods do not accumulate. `offer_frame` admits a deferred ancillary
  encoder only between reports, using the same frame storage.
- `collector-tls` adds `collector::Upload`, an optional adapter for an already
  connected, pinned TLS socket. Authentication and I/O advance synchronously
  on the caller's existing service turns. The caller owns connection admission,
  retries, deadlines and waits. BLE callers can use `Publisher` over the
  connectivity service's paired stream.

A capability implements `collector::Report` for its own message type and
selects a bounded owned frame. It owns schema, encoding, framing, size limits
and peer compatibility. Protobuf schemas use the
[shared host code generator](../../tools/protobuf-codegen/README.md); telemetry
itself needs no Protobuf runtime. For ordered high-rate capture, the shared
`messaging::pooled` API supplies bounded storage and explicit overload;
the capability chooses the sample layout and draining policy.

Keep the sample and frame types fixed-size or reserved before use. The
publisher has no allocator or worker of its own. Each service turn attempts
at most one write and one flush. A report's in-flight frame expires after
three seconds. Retire a failed stream and reset its publisher before sending
to a replacement; its partial suffix must never enter the new stream. Keep
`Reports` across reconnects to preserve the interval allowance. Actual native
I/O progress and codec bounds require qualification on the target.

[Navigation telemetry](../navigation/README.md#navigation-telemetry) uses these same
operations with its own IMU/GNSS schema, capture pool and peer protocol. A
consumer of generic telemetry does not depend on this navigation service.

The [independent consumer fixture](../../tests/host/fixtures/telemetry-consumer/README.md)
shows a capability-owned voltage Protobuf schema using generic reports.

## Structured and system logs

Inject `logs::Sink<T>` into a producer that publishes typed values. For ordinary
records, the additive `queued-logs` functionality provides a preallocated bounded
inbox, a drop-newest count and retained source status. Implement `logs::ProtoLog`
for the capability's value to encode it into a caller-owned slice. The consumer
calls `Source::offer` on its existing execution owner. For high-rate scalar capture,
use an existing pool implementing the same sink. `logs::Disabled` needs no storage.
Composition chooses the source, admission rate and destination. Producers require
no connection, file or transport knowledge.

`logs::Stream<N>` admits one frame at a time, encoding a Protobuf record or reading
up to 96 raw syslog bytes directly into that frame. `logs::SystemLogs` supplies the
existing bounded read cadence. `collector::Upload::service_logs` advances the same
pinned TLS connection used by other collector deliveries.

Each frame has a 16-byte header followed by a schema name and payload:

| Offset | Field |
| --- | --- |
| 0 | ASCII `NXL1` |
| 4 | Kind (1 Protobuf, 2 raw syslog) |
| 5 | Schema-name length (0 for syslog, 1–63 for Protobuf) |
| 6 | Payload length, little-endian u16 |
| 8 | Stream sequence, little-endian u64 |

Schema names identify capability-owned messages (including their versioned package).
The selected stream and receiver impose a stricter frame bound; Motion Tracker uses
768 bytes. Unknown schemas can be retained as opaque payloads. Native syslog is a
byte stream with unknown native overwrite loss. Sequence numbers count admitted
frames within one source lifetime. A new live stream starts at zero; the persistent
journal recovers its sequence from disk. Source rejection remains separately
observable at the source. Live reconnection may replay the same sequence and bytes;
the persistent protocol below adds durable acknowledgment.
`read_frame` checks complete frames in bounded caller storage for host receivers.

## Persistent logs and reconnects

For retention across link loss, enable the independent `persistent-logs`
functionality and start `logs::persistent::Recorder` with a mounted directory,
segment byte limit and bounded source adapter. It owns the blocking file work.
The same `Sink<T>` can publish to independent bounded destinations for live
and stored data. The live route's buffers and progress remain independent.

The journal holds `ACTIVE.NXL` and `OLD.NXL`, each at most the selected byte
limit. Each NXL1 frame is followed by a little-endian CRC32. The storage owner
synchronizes writes every second and before rotation; only synchronized frames
are eligible for upload. It repeats capability decoding metadata at each
segment boundary using the source adapter. Restart scans the two files,
retains their sequence numbers and truncates an incomplete active tail. The
scan runs on the storage worker and capture begins after recovery; its work is
bounded by twice the segment limit and cancellation is checked between records. A
checksum error or an oversized existing file fails closed. Rotation retires
whole oldest segments, including records still awaiting delivery if the
outage exceeds the retention limit. Gaps remain visible in the sequence.

When upload is selected, the current communications owner takes one 4,096-byte
batch (16-byte `NXP1` header containing length and last sequence, then complete
NXL1 frames). A durable receiver returns `NXA1` followed by that last sequence
as a little-endian u64, after validating and synchronizing the received bytes.
The sender retains the same batch until the receipt arrives and restarts its
write on a replacement connection. Receipt loss or device restart can replay
records, so gateway consumers must retain device identity and interpret
sequence numbers within the journal lifetime. The device does not persist a
separate acknowledgment index. The two-file limit applies independently of
successful upload. Use `nxrs-gateway-telemetry <new archive> <byte limit>
--acknowledged` with an admitted duplex connection; its library accepts an
existing per-device archive file.

The store has one 12 KiB worker stack, one fixed frame and scan workspace, and
one optional 4 KiB replay buffer. Source queues and native filesystem buffers
are separate bounded reservations. Explicit shutdown requests cancellation and waits
up to ten seconds for the file owner to finish. On timeout the handle remains
available for retry. Dropping the handle requests cancellation without waiting
for a filesystem operation. The caller must preserve exclusive ownership of the
directory until the worker finishes. File opens and closes during rotation use
ordinary filesystem allocations. The active file uses one handle for writes and
replay because NuttX FAT caches the last sector per open handle. The previous
segment is immutable and has its own read handle. A file error stops recording and is retained
in the worker result; producers must have explicit overload behavior. Filesystem
power-loss guarantees depend on the selected medium and filesystem. A FAT
volume is not a transactional database. The journal's validation does not
protect arbitrary FAT metadata corruption or card removal during a write.
