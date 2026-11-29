# Time synchronization

`nxrs-time-sync-service` supplies a synchronous UTC discipline owner. Import the
library as `time_sync`, give it one [`time::Control`](../../hal/time/README.md),
and deliver observations from already admitted sources. It selects a usable
reference, seeds an unknown clock, requests bounded smooth corrections, and
reports measured quality. The caller drives it from an existing execution owner.
The controller creates no worker, queue, socket, timer executor or heap allocation.
The `ntp` module can acquire a sample through a caller-supplied std UDP socket,
with no additional crate dependency or execution owner.

Read clocks and wait with Rust std. The distinction between system-clock control,
source acquisition and retained hardware time is defined in the
[architecture](../../docs/architecture.md#time-synchronization-ownership) and
[HAL architecture](../../docs/hal-platform-architecture.md).

## Compose one owner

This composition excerpt has two admitted sources. Its numbers illustrate a
policy; qualify oscillator and read-resolution bounds for the actual board.

```rust
use std::time::Duration;
use time_sync::{Controller, Error, InitialTime, Policy, Source};

fn compose<C: time::Control>(clock: C) -> Result<Controller<C, 2>, Error> {
    Controller::new(
        clock,
        Policy {
            accuracy: Duration::from_millis(5),
            refresh_interval: Duration::from_secs(60),
            max_holdover: Duration::from_secs(3_600),
            max_slew_time: Duration::from_secs(60),
            clock_resolution: Duration::from_micros(100),
            drift_ppm: 20,
        },
        [Source { priority: 0 }, Source { priority: 1 }],
        InitialTime::Unknown,
    )
}
```

Use `InitialTime::Unknown` when the product explicitly authorizes one seed step.
Use `Preserve` when an existing system clock must not be stepped implicitly,
including after an explicitly validated RTC restoration. `Preserve` does not
certify UTC quality. Construction validates the policy and cancels any inherited
adjustment before source admission; a failed cancellation is returned to the
caller. Providers without slew support skip adjustment operations.

The controller retains exactly one observation for each of its N source slots.
The caller assigns those slots to real sources and establishes their trust.
An observation with a small claimed uncertainty does not make an untrusted
network server trustworthy. Fresh sources precede holdover sources, then lower
priority numbers win. Within the preferred tier, smaller aged uncertainty wins.
Equally preferred sources must share a common possible UTC interval; conflicting
evidence cancels a pending correction and returns `Conflict`.

## Admit UTC at its measurement epoch

Capture `controller.epoch()` before starting a measurement. Deliver an
`Observation` containing that token, its source slot, the local `Instant` at
which its UTC value applies, and an assumed absolute error bound. UTC uses the
POSIX timescale; adapters must agree on leap-second handling. The uncertainty
must include receiver quality, epoch association, capture quantization and
transport delay. A statistical standard deviation is not an absolute bound.

Delivery time is not automatically the measurement epoch. Do not reinterpret
numeric GNSS ticks as an opaque std `Instant`, or label an old exchange with a
new post-wake epoch. [`gnss::Event::Time`](../../hal/gnss/README.md#receiver-time)
now supplies UTC independently of position through the existing receiver
session. `navigation::observations::Observation::gnss_time()` exposes that report
and the original callback receipt `Instant`, before queueing. Direct HAL
consumers can capture the same receipt time in their sink.

These are receiver data, not an automatically admitted clock observation.
Qualify provenance, receiver error and epoch-to-receipt delay before assigning
UTC and an absolute uncertainty to a local `Instant`. `time_accuracy_ns` is an
estimate; it is not the controller's `uncertainty`. An aiding write or valid UTC
echo must not renew confidence in the clock that supplied the aid. Capture the
controller epoch before starting acquisition, preserve it through delivery,
and reestablish source admission after sleep. The generic controller needs no
GNSS dependency or additional worker to consume a qualified observation.

`observe` rejects a wrong source/epoch, pre-construction or pre-resume data,
future timestamps, observations older than `max_holdover`, non-increasing source
timestamps, and unacceptable uncertainty before replacing retained evidence.
Representability checks fail explicitly. Accepted evidence may remain retained
after a backend operation fails, but the operation is not reported as applied.

## Acquire a bounded NTP sample

`ntp::Query` performs one plain unicast NTPv4 exchange. It returns an
`Observation`; it never changes the clock. The existing connectivity or service
owner retains the query and passes a completed sample to `Controller::observe`.
No socket HAL, network worker, retry queue or separate source registry is needed.

Start an exchange with a dedicated, already-bound `std::net::UdpSocket`, a numeric
server `SocketAddr`, an admitted source slot, the current controller `Epoch`, a
fresh unpredictable nonzero eight-byte nonce, and `ntp::Config`. The query sets
the socket nonblocking, connects it to that peer and sends one request. Binding
to an ephemeral local port is appropriate when product network policy permits.
DNS, interface selection, server admission and nonce generation belong to the
caller; do not derive a nonce from an uninitialized wall clock.

Configuration contains the exchange timeout, an explicit `SystemTime` era pivot,
the local oscillator drift bound in ppm, and a bound on each `Instant` read's
resolution. The pivot may come from provisioning, a build date or validated RTC
retention. It must be within half an NTP era (about 68 years) of the source time.
The sampler never reads the current wall clock to choose an era, so an unknown
startup clock does not prevent acquisition. Exact half-era ambiguity is rejected.

Each `poll` receives at most one datagram and returns `Ok(None)` while pending.
The fixed monotonic deadline never extends for unrelated or malformed traffic.
`deadline()` is the timeout, not a readiness notification: call `poll` at the
existing owner's network cadence or on qualified socket readiness. Waiting until
the timeout before polling would discard the sample. Excess delivery or polling
delay also increases uncertainty and can make the sample unusable for policy.

The receiver accepts exactly 48 bytes, the selected peer, NTPv4 server mode and
the original nonce. It checks the source address returned by `recv_from` even
on the connected socket. It validates stratum, timestamp ordering and representability
using the packet fields defined by [RFC 5905](https://www.rfc-editor.org/rfc/rfc5905.html).
An associated `RATE` reply returns `RateLimited { minimum_interval }`; the caller
must reduce its request rate, taking this bounded hint and its previous interval
into account. The hint is clamped to 64–8192 seconds; the upper limit follows
[RFC 8633 §5.4](https://www.rfc-editor.org/rfc/rfc8633.html#section-5.4).
`DENY` and `RSTR` return `Denied` and require retiring that server.
Unsynchronized servers return `Unsynchronized`. Announced leap insertion/deletion
returns `UnsupportedLeap` until a coordinated POSIX leap policy is implemented.
Extensions, authenticated NTP/NTS, broadcast and interleaved mode are outside
this source's contract. Peer and nonce matching do not authenticate UTC.

The sample's `at` is the `Instant` captured immediately after receiving the
reply. For measured round-trip duration M, per-read resolution q and oscillator
bound p ppm, the sampler uses the conservative elapsed upper bound
`R = ceil((M + 2q) × 1,000,000 / (1,000,000 − p))`. It estimates UTC as the
server's transmit timestamp plus `floor(R / 2)`, with uncertainty
`ceil(R / 2) + B`. B includes the server's root dispersion, half its nonnegative
root delay, precision and timestamp conversion rounding. Negative root delay
contributes zero. Server processing and local scheduling remain in R; the source
does not assume symmetric network latency or subtract processing time. B assumes
an admitted server reports truthful error metadata; it is not an independently
proved absolute bound. The controller still applies its own admission budget.

Success and terminal errors complete the exchange; another poll returns
`Completed`. Drop the query to release its socket, including after an error.
Keep at most the number of outstanding exchanges that the existing owner has
budgeted. Dropping an `Option<Query>` on network loss, interface change, sleep or
shutdown cancels acquisition without another task to join. A later exchange
needs a new nonce and the current controller epoch. A result always retains the epoch
captured at start, so a delayed pre-sleep result cannot be relabeled after resume.
The query uses fixed Rust storage; the socket and native network buffers retain
their normal OS resource costs.

The target must qualify std's nonblocking UDP behavior. In the pinned NuttX
source, unbuffered UDP send waits for transmission even with `O_NONBLOCK`; the
[NTP qualification profile](../../tests/profiles/mps2-an521-ntp.toml) therefore
requires `NET_UDP_WRITE_BUFFERS`. Its loopback witness does not qualify a physical
interface's address resolution, driver scheduling or resource contention. The
profile also disables `NET_UDP_NOTIFIER`, whose transmit-drain path can otherwise
wait during socket close despite nonblocking mode. Deadline checks cannot
interrupt these kernel waits. Keep send, receive and close qualification with
the product's network transport before activation.

The [UDP progress fixture](../../tests/nuttx-std/udp-progress/README.md) exercises
the IPv4 raw TUN path used by the Stamp cellular transport on ESP32-S3 QEMU.
The Stamp and matching simulator profiles use one fixed UDP write entry, reuse
the existing I/O buffers, and disable transmit-drain notifications and linger.
Raw TUN avoids the Ethernet/Wi-Fi ARP wait. The witness covers an isolated
socket owner with native network work; it does not establish physical modem
latency or general network contention bounds.

## Correct and verify

`observe` admits evidence and reconciles immediately. `poll` checks current
native progress and then brackets a std `SystemTime` read with two `Instant`
reads. It projects the source UTC to that measurement epoch and includes the
full read bracket, configured read resolution and one microsecond of correction
granularity in the error bound.

For an observation age A measured by `Instant`, oscillator bound P ppm adds
`ceil(A × P / (1,000,000 − P))` to source uncertainty. This includes the slow-clock
worst case when P is specified relative to actual elapsed time. Policy rejects
P at or above 1,000,000. These are assumed bounds: the controller cannot discover
oscillator accuracy or prove that a source's uncertainty is truthful.

The measured signed offset is the new remaining correction. For example, after
3 ms of an 8 ms correction has been applied, new evidence may measure the clock
as 6 ms slow. Replacement requests +6 ms. It does not combine that measurement
with the old +5 ms residual. When the residual still agrees with the measurement
within uncertainty, the controller preserves it to avoid resetting progress.

Initial seeding consumes its one step only when the projected reference still
fits the accuracy budget. A successful set reports `Checking` until a later
paired read verifies alignment. An ambiguous set failure consumes step permission
without claiming initialization; retrying evidence must not cause another
unannounced discontinuity. Initialization and seed permission remain separate
from freshness, adjustment completion and current accuracy.

For an initialized clock, the permitted slew offset is the provider's reported
rate multiplied by `max_slew_time`. The qualified 500 ppm provider can correct
30 ms within a 60-second budget. A larger discrepancy, or a needed correction on
a provider without slew support, cancels the residual and returns
`StepRequired { offset_us }`. The product must decide whether to authorize a
discontinuity, corroborate sources, or continue with degraded quality. The
controller never regains seed permission merely because time became stale.

If the measured clock is already within the accuracy budget, or the error cannot
be distinguished from measurement uncertainty, a remaining correction is
cancelled. Cancellation returns `Checking`; another read establishes quality.
A zero pending correction alone is insufficient for `Synchronized`.

## Drive deadlines and interpret status

`Status` is a historical measurement at `checked_at`. `last_status` retrieves
that record; `poll` obtains a current one. Do not cache a synchronized result as
an indefinitely valid readiness flag.

| State | Meaning and caller action |
| --- | --- |
| `Unknown` | UTC has not been verified or deliberately seeded; obtain usable evidence. |
| `Checking` | A step/cancellation was accepted; poll for readback. |
| `Adjusting` | A correction remains active; poll at `check_at` or on new evidence. |
| `Synchronized` | A fresh reference, no remaining slew, and the measured absolute error bound satisfy policy. |
| `Holdover` | The clock was initialized, but its reference needs renewal or no longer establishes the required accuracy. |
| `StepRequired` | Smooth recovery cannot satisfy the configured correction budget; product recovery is needed. |
| `Conflict` | Equally preferred sources disagree; obtain new credible evidence. |
| `Fault` | A backend/read/arithmetic failure prevents a current quality claim. |
| `Suspended` | Source evidence is invalidated and new observations are refused. |

`refresh_at` requests another source observation by the earlier of the periodic
interval and the point where oscillator drift consumes the accuracy budget.
Connectivity or GNSS availability can prompt an earlier observation. A deadline
does not start acquisition; the caller owns network timeout, retry and power
policy. If a source is unavailable, use its existing backoff and lifecycle events
instead of repeatedly polling an expired deadline.

`check_at` requests adjustment completion or immediate readback. With no
correction and no fresh evidence to check, it is `None`. At `refresh_interval`
the reference enters holdover. Beyond `max_holdover`, extrapolation stops, any
residual is cancelled and `error_bound` becomes `None`. An absent source does not
stop unrelated acquisition. Backend failures also clear quality/pending claims:
an I/O failure can occur after a native change and is not a rollback guarantee.

## Suspend and resume

Call `suspend` before an unqualified monotonic continuity boundary. It invalidates
all source evidence and refuses observations even if native cancellation fails.
Handle that error before allowing sleep. Quiesce or drain acquisition as required
by each producer; epoch tokens also reject delayed pre-sleep deliveries.

The board/OS must restore clock accounting before calling `resume`. Resume
cancels any inherited correction, starts a new source epoch and sets the minimum
accepted observation time. It preserves initialization and does not authorize a
step. Fresh evidence can then drive smooth recovery or `StepRequired`.

This lifecycle API does not measure elapsed sleep time, restore an RTC or make
`Instant` portable across suspend/reset. A reset-on-wake path constructs a new
controller; never persist `Instant`. Existing `hal/rtc::Clock::set` also changes
the OS clock and must be coordinated with this single writer. Physical RTC
validity, retention completion and board sleep behavior remain separate gates.

## Evidence and current integration

From the repository root, `cargo test -p nxrs-time -p nxrs-time-sync-service`
runs the host contracts using fake controls without changing the host clock.
The [NuttX integration fixture](../../tests/nuttx-std/time-sync/README.md)
uses the production APIs, controlled MPS2-AN521/QEMU timing and a same-profile
image comparison. Its synthetic observations test discipline; they do not
qualify an external UTC source.

The retained dense-read captures predate the duration-arithmetic simplification;
replay them at their documented source revision. The separate
[release footprint consumer](../../tests/nuttx-std/time-sync/footprint/README.md)
compares the original and simplified implementations with matched release
settings and checks seed, slew readback, and suspend/resume on the target model.

The [NTP fixture](../../tests/nuttx-std/time-sync/ntp/README.md) checks the sampler
through real std UDP sockets and the controller on the NuttX target model. Its
separate minimal consumers measure the NTP increment over an existing UDP path;
the runtime witness and native network enablement are not that increment.

No product selects this service yet. GNSS time reporting independent of position
and bounded NTP sampling are available. Product source admission and refresh,
GNSS physical timing and provenance, physical RTC retention and application sleep
integration remain tracked in
[case #490](https://github.com/yongkyuns/nxrs/issues/490). Motion Tracker's existing
historical capture-to-UTC mapping is unchanged.
