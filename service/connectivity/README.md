# Connectivity

A tracker may have Wi-Fi, cellular and a paired phone available at the same
time. Summary uploads can tolerate metered cellular data, while large map
transfers usually cannot. Connectivity provides a shared way to request an
admitted IP route and manage an authenticated BLE session. The product supplies
the permission, endpoint, data budget and protocol.

For pinned IP connections, `Endpoint::parse` validates an IPv4 address and
SHA-256 certificate pin. The application supplies the parsed endpoint and
retains its dial and route policy.

## IP session

`connectivity::open(config, wake)` returns a caller-owned `Session`. Choose
`System` for ordinary OS networking, `Wifi` for a managed station, `Cellular`
for managed PPP, `WifiCellular` for both managed bearers, or `Offline` for
no IP route. Fixed-route constructors `open_wifi` and `open_cellular` retain
only their own adapter. Opening both requires both configured HALs and successful
initial admission. If opening the second link fails, stop the first through
its HAL before returning the error. Once open, the two links progress and stop
independently, including when one reports a terminal failure.

Supply a bounded task-context wake callback for the existing owner.
Call `poll` on wake or at `next_service()`. Obtain one retained `routes()`
snapshot each turn and ask it to admit each operation:

```rust
use connectivity::RoutePolicy;

let routes = link.routes();
let summary = routes.admit(RoutePolicy::AnyConfigured);
let map = routes.admit(RoutePolicy::WifiOrSystem);
```

The policies explicitly permit the configured bearer. `WifiOnly` permits
only managed Wi-Fi. `WifiOrSystem` also permits OS-managed networking.
`AnyConfigured` additionally permits cellular. Wi-Fi and system routing
have unknown actual data costs. The product treats cellular as metered.
When both managed links are eligible Wi-Fi wins, and cellular is selected
during loss of the Wi-Fi route only for operations that permit it. There is
no implicit fallback to the OS route or phone relay.

Each admission has its own session identity, link generation, interface index
and reported address. Compare it with the freshly selected admission before
progressing pending and active connections. A change or loss retires that
operation's socket and authentication context. An addressed link does not
prove server reachability. TCP connection, peer authentication and application
permission remain separate.

Pass the admitted route's `interface_index()` to
`tls::TcpDial::start_on`. Only explicitly selected System admits ordinary
OS routing. A managed route needs an interface index and native binding support.
The dial fails before connecting if native binding is unsupported.
NuttX profiles that admit managed TCP routing enable `CONFIG_NET_BINDTODEVICE`.
The Wi-Fi provider reports its interface index and observed link losses.
Cellular additionally reports its IPv4 address and changes its generation on
address replacement. Wi-Fi address changes without an observed link transition
and underlying System route replacements are remaining provider limitations.

`WifiAuth::Open` explicitly requests an open network. `WifiAuth::Wpa2Personal`
requires a valid passphrase. Admission uses the Wi-Fi HAL's typed credentials,
and the provider rejects unsupported modes. Empty or malformed protected
credentials fail before the radio opens. The product controls provisioning and
custody. Current Home Cam settings provide versioned records and checked
readback with the radio stopped. They do not establish protected key storage.
Motion Tracker reads a passphrase file during configuration and
passes its credential to the association owner.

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

`ble::relay::Relay` supplies one bounded, caller-polled byte tunnel over an
admitted authenticated connection. Product code approves the destination and
multiplexes message tags with its own protocol; the relay preserves partial
writes and retires old streams on connection loss. It owns no worker or route
selection. Navigation telemetry uses this tunnel for phone-assisted requests.

Supply a legacy byte-stream service, optional notification service, a TLS
identity and an expiry deadline. `ble::listen` accepts a wake endpoint,
including a parked thread without an additional allocation.
`ble::Pairing::poll(now)` advances the listener and handshake, retires a peer
on a transport failure or a stalled 30-second handshake, and releases both
connection and listener on pairing lease expiry. Only an authenticated peer
can access the application byte stream. A timed-out handshake releases its
slot while the pairing lease remains valid. The NuttX notification transport
also retires a link when queued bytes make no cumulative acknowledgment
progress for three seconds. Forward acknowledgments renew the deadline;
notification retries and controller credit returns alone do not. The deadline
uses the existing transport wait and allows transient stalls to recover within
the bounded capture window. In a diagnostic build, the timeout reports queued
and sent bytes and controller pressure. `authenticated_peer()` is a
running-program connection identity admitted only after TLS authentication.
It changes on reconnection, even when the pairing secret is unchanged, and
is absent after expiry before another poll. Callers compare this identity
with the one that admitted their pending operations before accepting a reply.
The temporary pairing secret authorizes the scoped connection. Product
protocols determine which operations that connection can perform.
The telemetry service supplies its UUIDs and protocol-specific framing, capture
and flow control.

A product with an admitted credential store can call `Pairing::with_key` to
open a new lease with a commissioned key. Resumed leases conceal the code
until an explicit local reveal request. This preserves the same handshake
deadline, connection teardown, and lease expiry as ephemeral pairing.
Credential generation, storage, rotation and subsequent listener admission
remain product policy.

## Bounded control, live data and history transfer

The optional `ble-transfer` feature exposes `ble::transfer::Transfer` for
products that need both current samples and resumable committed recordings.
It advances the existing caller-owned `Pairing` and its TLS byte stream.
No second radio owner or worker is created.

Call `Transfer::service(&mut pairing, now)` on the product's communication
turn. When `Turn.progressed` is true, service another bounded turn after
handling product events; buffered TLS bytes and a completed write may have no
further readiness notification. When false, wait on existing readiness,
product wakes, or the earliest `next_deadline()` and Pairing deadlines.
WouldBlock alone does not request another turn. A returned control carries
its authenticated peer lifetime
and monotonically increasing command ID. The product defines the payload
meaning and verifies the current `pairing.authenticated_peer()` again before
performing a delayed action. Use that identity when offering any response
or live block. Queue admission returns Busy without changing the pending
message. A disconnected or replaced peer discards all of its pending frames,
control IDs and record progress; the next authenticated peer explicitly resumes.
There is no unauthenticated transfer entry point.

For a history request, claim `take_history_request()` and send the cursor to
the storage owner. That owner uses the [recording service](../recording/README.md)
to read and validate a complete committed batch. Supply its returned metadata
and payload to `offer_history(demand, record, bytes)`, which retains only a
bounded chunk. Use `offer_history_status` when the record cannot be read. A
peer must acknowledge the exact next byte offset of each chunk before the
next demand is issued. After the final acknowledgement, the peer requests
the next record or stops. A replacement peer can explicitly resume a
committed record at an offset it saved. User/peer authorization beyond the
authenticated Pairing lease, capture session meaning, command execution, local
record selection and retention policy remain the product's responsibility.

### Version 1 plaintext frame inside TLS

Each little-endian frame has a ten-byte header, containing magic `NW` (two
bytes), version (one byte, value 1), kind (one byte), body length (`u16`)
and ID (`u32`). Bodies have these bounds and directions.

| Kind | Direction | Body |
| --- | --- | --- |
| 1 Control | Both | 1–64 opaque product bytes; independent control IDs increase per lifetime |
| 2 Resume | Peer to device | History ID (`u64`), record ID (`u64`), offset (`u32`); nonzero request ID strictly increases across incoming Control and Resume |
| 3 ACK | Peer to device | Same cursor and next contiguous offset; ID equals the current Resume ID |
| 4 Live | Device to peer | Source metadata plus 1–220 opaque payload bytes; header ID zero |
| 5 Record | Device to peer | Cursor and byte offset, total record length (`u32`), source metadata, 1–196 payload bytes; ID equals the current Resume ID |
| 6 Status | Device to peer | Cursor and requested offset plus one status byte; ID equals the Resume ID, ends request without another ACK |

Source metadata is 36 bytes. It contains stream ID, first sample index and
monotonic observation time in microseconds (three `u64`), sample count and
preceding missing count (two `u32`, missing count zero means none and
`u32::MAX` means unknown), payload format and payload version (two `u16`).
A 20 ms IMA ADPCM block of 164 bytes uses 210 plaintext bytes with this
metadata and frame header. Status codes 1 through 8 respectively mean
Expired, NotCommitted, Incomplete, Corrupt, AmbiguousIdentity, Unavailable,
WrongHistory and InvalidOffset. Invalid or replayed requests and wrong ACKs
retire the peer. Product-level application integrity relies on the existing
authenticated TLS connection.

### Progress and footprint

There is one control, live and history output slot and one small input frame.
Finish any immutable partial TLS frame and flush before sending the next
control, live or history slot, in that priority order. Once TLS accepts all
live plaintext, the same slot can hold one fresh sample while the preceding
ciphertext drains. The original flush deadline and live-pending barrier stay
active, so this adds no payload buffer and terminal control still follows
delivery of all admitted live data. A slow history ACK
does not block the other slots. A queued history chunk waits for spare
capacity; once selected, its write/flush has a 100 ms deadline so a stalled
partial history frame cannot monopolize the stream. At the modeled 10.5 kB/s
live rate a maximum-size history frame represents about 25 ms of progress;
the 100 ms deadline is an initial bound with margin, pending RF qualification.
Control writes have a 500 ms deadline from offer. A live block carries its own
freshness deadline capped at 500 ms from offer. An expired untouched live block
is reported explicitly; expiry of a partially admitted frame retires the peer.
A partial received frame has a two-second deadline. History must progress
within five seconds from Resume or the previous exact ACK, including a storage
read, waiting for spare capacity, and the next ACK. A timeout retires the
peer; the replacement can resume at its last verified offset. Only the existing
execution owner performs I/O; radio service does not read or erase flash.

The host `Transfer` state is 944 bytes, including 680 bytes of frame storage
(74-byte control and input frames and two 266-byte output frames). The
record provider's read buffer is caller-owned. At 50 audio blocks/s the
wire carries 10.5 kB/s of application plaintext, plus TLS and BLE framing.
Each offer copies at most one bounded payload into its fixed slot. There is
no per-frame heap allocation in the protocol code. The deterministic local
peer tests deliver 1,000 IMA-sized blocks on a controlled 20 ms timeline
with 64-byte write progress and five 2 ms service turns per block. They
check independent wire bytes, partial reads and writes, flush stalls,
prioritized live/control during missing history ACK, bounded history and
partial-write progress, live expiry, exact resume offsets, retirement and
invalid/replayed frames. This covers the portable protocol
state machine. The native authenticated BLE data-plane rate, target stack,
linked bytes and physical RF are still qualification gates.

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
their own configuration. No new worker, queue, or heap-backed route registry
is required for selection. Opening a dual session admits the existing two
HAL owners, including their native resources and stacks.

## Qualification

The route controls cover deterministic preference, denied cellular fallback
for maps, recovery to Wi-Fi, interface identity reuse across sessions, and
independent advancement and retirement after a bearer fault. Host credential
and pairing controls refuse malformed protected credentials, retire incomplete
authentication at its deadline, and preserve the listener for a later peer.
Native macOS tests use the TLS SDK to check pairing expiry and peer retirement.

The [Motion Tracker coexistence fixture](../../tests/nuttx-std/tracker-sim/README.md)
runs the actual NuttX firmware, PPP stack, TLS and BLE peripheral path in
ESP32-S3 QEMU with simulated devices and a local collector. The startup
control checks two live IP interfaces by observing an ordinary TCP SYN on
the first interface and an explicitly bound SYN on the second. Both test
interfaces retire before the tracker starts.

The wall-clock export test delivered 9,070 samples from each IMU at 100 Hz
and 181 GNSS fixes at 2 Hz across about 91 seconds of source time. There were
zero sequence gaps despite three PPP outages, transient controller-credit
stalls and lost BLE notifications and acknowledgments. The collector
authenticated again after every outage. With all cumulative acknowledgments
withheld, the transport retired the link in 3,000 ms of source time with
505 of 992 capture slots occupied. A fresh session with the same pairing key
then exported at full rate without gaps. Three checked restart and recovery
cycles returned both heaps to their warm allocation and largest-free-block
measurements. With the previous 19 KiB reservation the communications worker
had at least 3,640 of 19,224 stack bytes free (18.9%), above the 15% minimum
and below the 20% warning target.
The 256-byte stack guard detected an intentional overwrite.

The map test transferred 14,666 bytes over the paired phone path while PPP
was online, including recovery from a deliberately dropped write. The display
crossed a tile boundary and export continued at 100 Hz per IMU and 2 Hz for
GNSS without gaps. The PPP collector received no map traffic.

The progress deadline added 120 B to the linker's ROM usage and 16 B to
static RAM in the matched diagnostic QEMU build, with identical effective
Kconfig. The extra TUN slot is specific to the startup control. The physical
CoreS3 profile uses its normal Wi-Fi interface and PPP connection.

A physical CoreS3 test with the Mac BLE peer delivered 10,152 and 10,052 IMU
samples and 200 GNSS samples in 100 seconds of full-rate export with contiguous
sequences across three WPA2 reconnects. Negotiated transmit and receive lengths
were 251 bytes. Injecting a five-second notification admission stall retired
the link in three seconds at 535 of 992 capture slots and permitted fresh
authenticated export. A subsequent 50-second stall retired the link before the
capture filled and a fresh session resumed full-rate delivery after the stall. The physical run measured a peak of 16,640 bytes for the
communications worker, establishing the common 21 KiB stack reservation.
The iPhone recording recovery deadline is qualified by the native simulator
tests; physical iPhone archive qualification remains separate.

A matched release build of Motion Tracker on `m5stack-cores3-stamp-catm`
compares main at `75248859` with the route admission and pairing changes.
The firmware uses the same pinned compiler, SDK, profile and byte-identical
effective Kconfig.

| Measure | Main | With route admission | Change |
| --- | ---: | ---: | ---: |
| Linked flash | 1,402,997 B | 1,407,769 B | +4,772 B |
| Packaged image | 1,431,876 B | 1,431,932 B | +56 B |
| Static RAM | 213,524 B | 213,524 B | 0 B |

Both builds passed target ABI and symbol checks. The CoreS3 measurements
establish linked resource cost. Simultaneous physical Wi-Fi/PPP/BLE throughput,
dynamic heap, worker stack headroom and transition latency remain to be
qualified under #657/#425.

The authenticated-peer lifetime change adds 284 B linked flash in the same
CoreS3 Stamp CatM product, with unchanged packaged image (1,431,932 B) and
static RAM (213,556 B), compared with the credential-custody build at
`ef7ec745` with byte-identical Kconfig. It adds no worker or heap allocation
to peer admission. The tracker regressions reject a phone map response when
the admitted peer changes, disconnects, or reaches its deadline. Retiring
the BLE relay discards its buffered bytes before further inner TLS progress.
Native TLS and host regressions passed; physical behavior and the updated
whole-firmware QEMU test remain separate qualification.
