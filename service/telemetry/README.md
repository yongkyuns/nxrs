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

The journal keeps numbered files under `SEGMENTS/`, each at most the selected
byte limit (maximum 2 MiB). The mounted filesystem determines total retention.
At startup and each new segment, the worker queries available space through
`os::storage` and retires whole oldest segments until the remaining active
segment fits, leaving 1% of
the volume free (at least 64 KiB and at most 64 MiB). Each NXL1 frame is
followed by a little-endian CRC32. The storage owner
groups sequential records in a pre-reserved 4 KiB write buffer and
synchronizes every second and before rotation. Only synchronized frames
are eligible for upload. It repeats capability decoding metadata at each
segment boundary using the source adapter. Two 96-byte checksummed index copies
record the oldest and active segment numbers, starting sequences and the last
checkpointed durable upload receipt.
Rotation synchronizes the old segment and empty successor before publishing the
new index; retirement publishes the new oldest segment before removing its
predecessor. Restart checks the index copies, completes a pending removal, and
scans only the active file, repairing an incomplete final record. A fixed-depth
directory tree bounds FAT directory lookup. Recovery reads at most one 2 MiB
segment regardless of retained history. Cancellation is checked between records.
Sealed files are validated as replay reaches them. A legacy `OLD.NXL` and
`ACTIVE.NXL` pair is scanned once and adopted without rewriting its records;
the one-time migration can take longer. Invalid checksums, missing files or
unrecoverable index damage stop the recorder and preserve the affected files.
Retired unuploaded records remain visible as sequence gaps. Filesystem capacity
discovery may itself take longer when FAT has invalid free-cluster hints. The
initial check completes before the storage capture starts, so this work does
not interrupt an active recording or block the independent live capture.

When upload is selected, the file owner prioritizes admitted capture over
historical upload. On an idle capture turn it reads one bounded chunk from the
durable file directly into the transferable buffer, checks each record's CRC
and compacts the frames in place. The communications owner takes one 4,096-byte
batch (16-byte `NXP1` header containing length and last sequence, then complete
NXL1 frames). A durable receiver returns `NXA1` followed by that last sequence
as a little-endian u64, after validating and synchronizing the received bytes.
The sender retains the same batch until the receipt arrives and restarts its
write on a replacement connection. The storage owner checkpoints the returned
cursor in the existing index at segment boundaries and clean shutdown. A
replacement collector identity (the pinned certificate in Motion Tracker)
starts at the oldest retained record. A lost receipt or abrupt reset can
repeat records within a segment, so gateway consumers retain device identity
and interpret sequence numbers within the journal lifetime. Capacity-based
retention applies independently of successful upload. Use `nxrs-gateway-telemetry <new archive> <byte limit>
--acknowledged` with an admitted duplex connection; its library accepts an
existing per-device archive file.

The store has one 12 KiB worker stack, one fixed frame and scan workspace, one
temporary 4 KiB buffered read allocation during recovery, one fixed 4 KiB
write buffer during recording, and one optional 4 KiB replay buffer. Source queues and native filesystem buffers
are separate bounded reservations. Explicit shutdown requests cancellation and waits
up to ten seconds for the file owner to finish. On timeout the handle remains
available for retry. Dropping the handle requests cancellation without waiting
for a filesystem operation. The caller must preserve exclusive ownership of the
directory until the worker finishes. File opens and closes during rotation use
ordinary filesystem allocations. The active file uses one handle for writes and
replay because NuttX FAT caches the last sector per open handle. The immutable
segment being replayed has its own read handle. File operations can wait for
the native device, independently of the nonblocking acquisition and live
communication paths. The capture pool bounds how much data can be retained
during that wait. If the medium fails or stays unavailable beyond that budget,
the terminal error or exact capture overflow is retained and reported.
Filesystem power-loss guarantees depend on the selected medium and filesystem. A FAT
volume is not a transactional database. The journal's validation does not
protect arbitrary FAT metadata corruption or card removal during a write.
