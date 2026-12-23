# Connectivity

Use the same connectivity interface whether the platform provides an existing
IP network, a managed Wi-Fi station, cellular PPP, or a BLE peripheral. The
product chooses its route and the protocol it wants to run over it.

## IP session

`connectivity::open(config, wake)` returns a caller-owned `Session`. Select
`System` for ordinary OS networking, `Wifi` for a managed station, `Cellular`
for managed PPP, or `Offline` for no IP route. The fixed-route constructors
`open_wifi` and `open_cellular` avoid retaining storage for other adapters.

Supply a bounded task-context wake callback that signals the existing event
owner. Call `poll` on a wake or at `next_service()`. Startup code can
use `wait_ready` with its own wait primitive. Read the retained state and
generation to retire connections when an owned link is lost or replaced.
A terminal polling failure remains visible in `state()`. Explicit stop waits
for native retirement within the owning HAL's budget. `Error::kind()` supplies the same portable
classification on every profile while retaining inline typed provider causes
for diagnostics.

An addressed link admits socket work. For outbound connections use
`state().egress()` and pass its optional interface index to the existing
`tls::TcpDial::start_on` operation. The OS-managed route allows the ordinary
socket route. An explicitly managed route requires an interface identity and
a supported native bind operation. The dial fails before connecting if either
is unavailable. The application never substitutes an ambient route for a
managed one.
The Wi-Fi provider publishes its selected interface index before Ready.
Cellular publishes its dynamically allocated PPP interface together with its
online address and generation. On NuttX a profile that admits managed TCP
routing enables `CONFIG_NET_BINDTODEVICE`.

The cellular HAL's 12-second stop deadline covers the SIM7080 guard times
and command deadlines (10.2 seconds total, plus scheduling margin). It closes
the existing cancellation pipe and waits for the PPP worker. On timeout the
route is unavailable and the UART, TUN resources and exclusive modem admission
remain owned by that worker. Retry stop to observe retirement. Drop cancels
without joining; successful late cleanup permits a new session. An unverified
return to command mode, a failed native UART/TUN close or worker failure
quarantines the modem until reset.
The host lifecycle test injects a stuck native operation, verifies cancellation,
retained admission, late completion and permanent failure. The existing PPP
QEMU fixture exercises the actual modem protocol and TLS recovery. A matched
Motion Tracker QEMU upload build linked 944,679 bytes of flash (+312 bytes)
and 94,452 bytes of static RAM (zero increase). The existing cellular worker
retains its 15 KiB stack reservation.

The Wi-Fi HAL handles disassociation, rejoin and recovery, and the cellular
HAL handles PPP negotiation and redial. There is no additional service thread.
Wi-Fi's managed station adapter in the HAL retains at most eight compact
station events and drains at most sixteen per turn. It excludes scan payloads
and preserves operation completions and ordered link transitions, including a
loss and recovery between two calls to `poll`. The connectivity service maps
the station state to the common route interface. Cellular uses its existing
task-context notifications, with an
optional coalesced ingress hint. System and offline routes allocate no
session heap, queue or worker.

## BLE

Supply a legacy byte-stream service, optional notification service, a TLS
identity and an expiry deadline. `ble::listen` accepts a wake endpoint,
including a parked thread without an additional allocation.
`ble::Pairing::poll(now)` advances the listener and handshake, retires a peer
on a transport failure and releases both connection and listener on expiry.
The telemetry service supplies its UUIDs and protocol-specific framing, capture
and flow control.

## Build selection

Applications declare the connectivity service dependency. The Wi-Fi and
cellular adapters are optional dependencies selected automatically by
`cargo nxrs build` from profile bindings. The default IP interface supports
system and offline networking without either HAL. Authenticated BLE pairing
is an independent software operation requested by its protocol consumer, which can omit the IP interface entirely.
`ble::AVAILABLE` reports whether the selected providers implement peripheral
operation and TLS pairing so a product can avoid reserving export buffers on unsupported
platforms. Host library tests may enable individual adapters with ordinary
Cargo features.

Motion Tracker and Home Cam compose these sessions using their existing
runtime owners. Network credentials and product endpoints remain part of
their own configuration.

## Qualification

The `esp32s3-qemu-tracker-coexist` test profile enables interface binding
and two TUN slots for its startup control. An ordinary TCP connection sends
its SYN through the first interface. An explicitly bound connection to the
same destination sends its SYN through the second interface, with that
interface's source address. Both interfaces are closed before the tracker
starts.

The full export qualification build delivered 9,180 samples from each IMU
at 100 Hz and 183 GNSS fixes at 2 Hz during three PPP reconnects with zero export sequence
gaps. Three joined restart and recovery cycles reclaimed the same SRAM and
PSRAM allocations and largest free blocks. The communications worker retained
at least 4,696 bytes of stack (24.4%), and the stack guard detected an intentional
overwrite. After the final fault and callback-retirement cleanup, the final
firmware passed the same two-interface control and the BLE map transfer and
dropped-write recovery test with full-rate export.

The final QEMU image uses 883,539 B of linked flash, 910,940 B of packaged
image and 143,244 B of static RAM, within the existing gates. The extra TUN
slot is test-specific. The physical CoreS3 profile does not need a second
TUN interface for Wi-Fi and PPP. The normal two-core Stamp CatM image
builds with Wi-Fi, BLE, cellular and PSRAM. Compared with the preceding
connectivity build under identical effective Kconfig, its linked flash grows
from 1,436,693 to 1,440,017 B, packaged image from 1,498,104 to 1,498,144 B,
and static RAM from 216,356 to 216,372 B.

Host tests cover stable error classification, retained terminal Wi-Fi
failures, generation changes during recovery and replacement, and admission
of only configured adapters. Native macOS tests verify loopback interface
binding, invalid interface rejection and BLE pairing expiry with the real
TLS SDK. The expiry test checks that the peer retires before its listener
and that later polls cannot accept another peer. Physical radio throughput
and simultaneous Wi-Fi/cellular operation require device qualification.
