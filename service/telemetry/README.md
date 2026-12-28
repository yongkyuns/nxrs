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
frames within one source lifetime; a new application invocation restarts the
sequence. Source rejection remains separately observable at the source. Reconnection
may replay the same sequence and bytes; delivery has no durable acknowledgment.
`read_frame` checks complete frames in bounded caller storage for host receivers.
A local writer can consume the same frames under its own bounded storage policy.
