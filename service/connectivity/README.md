# Connectivity

Use the same connectivity interface whether the platform provides an existing
IP network, a managed Wi-Fi station, cellular PPP, or a BLE peripheral. The
product chooses its route and the protocol it wants to run over it.

## IP session

`connectivity::open(Config)` returns a caller-owned `Session`. Select
`System` for ordinary OS networking, `Wifi` for a managed station, `Cellular`
for managed PPP, or `Offline` for no IP route. The fixed-route constructors
`open_wifi` and `open_cellular` have the same session interface.

Call `poll` on the opening thread after a readiness wake or
`next_service()` deadline. Read `state().ready()` before opening sockets and
use its generation to retire connections when an owned link is replaced.
An IP-ready state admits socket work. The socket protocol establishes actual
remote reachability. `take_ingress()` is an optional coalesced cellular
progress hint. End the protocol's sockets and call `stop()` to join native
work before releasing the session.

The Wi-Fi HAL handles disassociation, rejoin and recovery, and the cellular
HAL handles PPP negotiation and redial. There is no additional service thread.
Wi-Fi uses the existing eight-event bounded inbox, drains at most sixteen
events per turn and reconciles retained provider state. Cellular uses its
existing task-context notifications. System and offline routes allocate no
session heap, queue or worker. No implicit fallback occurs on acquisition
failure.

## BLE

The independent BLE pairing operation exposes `ble::Pairing`. Supply UUIDs
a TLS identity and an expiry time. Poll the bounded byte-stream listener and
handshake, then
use the authenticated connection for your own protocol. The service owns the
pairing key, peer state, expiry and connection retirement. The telemetry service
adds navigation-specific framing, capture and flow control.

## Build selection

Applications declare the connectivity service dependency. The Wi-Fi and
cellular adapters are optional dependencies selected automatically by
`cargo nxrs build` from profile bindings. The default IP interface supports
system and offline networking without either HAL. Authenticated BLE pairing is an independent software operation
requested by its protocol consumer, which can omit the IP interface entirely.
`ble::AVAILABLE` reports whether the selected providers implement peripheral
operation and TLS pairing so a product can avoid reserving export buffers on unsupported
platforms. Host library tests may enable individual adapters with ordinary
Cargo features.

Motion Tracker and Home Cam compose these sessions using their existing
runtime owners. Network credentials and product endpoints remain part of
their own configuration.

## Qualification

The existing `esp32s3-qemu-tracker-coexist` product test exercises BLE
pairing, full-rate sensor export, collector TLS, three PPP outages and three
complete joined restart and recovery cycles. The connectivity refactor passes
the existing flash, static RAM and stack budgets. The production dependency
receipt selects cellular alongside BLE and omits Wi-Fi.

| Metric | Previous CI build, same Kconfig | Connectivity build |
| --- | ---: | ---: |
| Linked flash | 875,731 B | 878,895 B |
| Packaged image | 910,140 B | 910,284 B |
| Static RAM | 142,924 B | 142,924 B |

The host-built QEMU firmware uses the same profile and effective Kconfig as
the prior CI measurement. Over the main export window it delivers 9,111
samples from each IMU at 100 Hz and 182 GNSS fixes at 2 Hz, with zero sequence
gaps. All three joined restart cycles recover the same SRAM and PSRAM
allocation totals and largest free blocks. The communications worker retains
at least 5,224 bytes (27%) of its stack in the recorded restart measurements.

Host tests verify the profile graph for no managed adapters, Wi-Fi only,
cellular only, both, and a BLE-only consumer. The Wi-Fi session test also
verifies that an addressed loss followed by recovery in one service turn
changes its route generation. The normal two-core CoreS3 Stamp CatM profile builds with PSRAM, BLE and both
managed IP adapters selected. Its packaged image is 1,498,104 bytes and its
static RAM is 216,356 bytes. The macOS Wi-Fi provider also builds and runs the
caller-owned session unit tests. Physical radio throughput and coexistence
require device qualification.
