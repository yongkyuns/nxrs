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
