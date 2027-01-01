# GNSS capability

`device::gnss::primary_gnss().open(sink)` returns a `gnss::Session`: stop, join, completion and drop accounting for
active acquisition. Receiver protocol operations remain in the UBX driver.

`gnss` owns acquisition, resource lifetime and the hardware-independent
fix API. `driver/peripheral::gnss::Receiver` defines bounded synchronous
configuration, restoration and measurement operations. `driver/ubx` implements
it. Services receive WGS84 coordinates, speed in m/s, and optional course in
radians. `altitude_m` is optional WGS84 ellipsoid altitude, and
`velocity_ned_mps` is optional north/east/down velocity in m/s. Positive down
means descending. The M9 driver preserves both fields for valid 3D NAV-PVT
fixes; a 2D fix leaves them absent. Mean-sea-level height and an assumed zero
vertical velocity cannot replace missing measurements.

`timestamp_us` uses the same monotonic clock as IMU samples.
`is_capture_time` identifies PPS-aligned fixes. Other fixes use reception time.

`GnssFix::quality` reports satellites used, estimated horizontal and vertical
accuracy in metres, speed accuracy in m/s, and optional position DOP (PDOP).
The optional satellite summary contains the receiver's visible-or-tracked count,
the count with synchronized code or carrier lock, and mean C/N₀ for tracked
satellites with a signal reading, rounded to whole dB-Hz. `age_ms` gives the
report's age relative to the fix epoch, up to one configured NAV-SAT interval.
`Event::Satellites` delivers the latest report independently of fixes. It
includes constellation, satellite ID, and C/N₀ for up to 24 strongest
measured signals. The report's aggregate counts cover the full receiver list.

## Receiver time

The u-blox driver decodes UTC from each checksum-valid NAV-PVT with valid
date, time and fully-resolved flags. The HAL emits it as an independent
`Event::Time`, including when position is unusable. Unix seconds and normalized
nanoseconds preserve signed fractional UTC. Civil second 60 is omitted from
this POSIX representation. Position and satellite health retain their own
events and freshness.

`Observation::gnss_time()` exposes the report and its callback receipt
`Instant`. The receiver accuracy field is an estimate at the solution epoch.
Clock synchronization requires a qualified association with the device clock
and an admitted UTC source independent of host aiding.

When a profile wires PPS, a UTC report can also carry `PpsTime`. The HAL
requires consecutive locked TIM-TP messages and GPIO edges, then matches the
whole-second navigation epoch to the most recent edge. `timestamp_us` shares
the IMU device clock. `local_instant()` projects that edge onto Rust `Instant`
using a bracketed read of the same monotonic clock. Its returned bound covers
conversion. Source admission also needs a bound for the receiver and the GPIO
interrupt timestamp. Use the stamp within the same continuous boot epoch.

## Receiver ownership

The NuttX provider owns a nonblocking UART. The CoreS3 profile declares a UART
resource and an M9 receiver. The [driver binding](../../driver/ubx/bindings.toml)
declares supported receiver/resource combinations. The composition crate in `platform/`
constructs the concrete receiver and exports named `&'static impl gnss::Device`
accessors. The HAL has no production UBX dependency. Each configured receiver
has its own static storage and ownership/fault state; aliases share that object.
Call `gnss::stream::start` for ordered receiver events with receipt time.
Create `gnss::stream::publication::<READERS>(fresh_for)` and call
`gnss::stream::start_published(device, publisher, sink)` for independent latest
fix and satellite readers. The ordered sink also receives UTC, aiding readiness
and receiver faults. No-fix and freshness remain explicit. The stream handle
retains one session and its terminal result, using one setup allocation for
type erasure. Optional `start_controlled` uses the same acquisition task. The HAL
reserves 6,144 bytes for each 32-bit native or recorded acquisition worker,
including its delivery callback. The live receiver recovery qualification
measured 4,528 of 5,912 usable bytes, leaving 23.4% headroom.

The mock receiver also rejects competing opens with `Busy`. It stays owned through
delivery and sink destruction after `request_stop()` or session drop. `join()`
waits for release.

The reusable `driver/ubx` crate runs M9 protocol transactions over an injected
byte stream. It uses `kinavis-ubx` for NAV-PVT decoding and configuration codecs.
It checks the wire checksum and summarizes the variable-length NAV-SAT report
one satellite at a time, using fixed storage. The HAL tracks a single current
receiver epoch for time, fix and no-fix reports. A position can improve from
no fix to fix at the same epoch, and UTC can be reported once independently.
Older reports cannot replace the current position or refresh source progress.

M9 navigation epochs use GPS milliseconds of week. Established epochs advance
within half a week, including week rollover. Before its first fix or resolved
UTC, a cold receiver may jump from uptime to a GPS time estimate and correct
that estimate when UTC resolves. The HAL permits that initial large forward
jump once and the first resolved UTC correction. A backward epoch after
establishment cannot establish a receiver reset. If navigation stops advancing,
the existing progress timeout ends the session and a joined reopen starts with
fresh epoch state. See the [NEO-M9N integration manual](https://content.u-blox.com/sites/default/files/NEO-M9N_Integrationmanual_UBX-19014286.pdf#page=52),
sections 3.12.1–3.12.3. [kinavis-ubx](https://github.com/KINAVIS/kinavis)

The receiver returns the verified navigation interval during configuration.
The UART worker combines the existing aiding deadline with a source-progress
deadline of four navigation intervals, with a one-second minimum. A new valid
fix or no-fix report renews the window independently of sink admission. Repeated
epochs, satellite/time-only reports and aiding traffic leave the deadline intact.
A repeated no-fix report cannot invalidate an already accepted position epoch.
The window tolerates delayed and fragmented reports and intermittent corrupt
frames if a new navigation epoch arrives before the progress check. At the
deadline, the worker allows one final bounded, nonblocking read so a partial
frame can finish after a delayed wake. The deadline itself is unchanged.
Loss of reports ends the session with `ReportTimeout`. Rejected frames without
a fresh navigation report end it with `InvalidData`. A valid no-fix stream can
continue throughout a GNSS signal outage. Cleanup preserves the original stream
fault and quarantines the device if restoration fails. No worker, queue or
allocation is added by this check. Host tests cover silence, corrupt data,
repeated epochs, no-fix operation, cancellation and reopen. The existing QEMU
fixture checks a live UART that stops sending navigation reports. The
coexistence product fixture also verifies that no-fix reports make the position
stale, a valid position recovers on the same session, and UART silence marks
GNSS as failed while both IMUs remain live. Reopening the joined tracker
restores all three sources.
A matched two-core Motion Tracker QEMU build against main `c9f75c0d` uses
`esp32s3-qemu-tracker-smp` with the existing probe overlay. The combined
progress checks and jitter handling add 1,652 bytes of linked flash, 56 bytes
of packaged image and 32 bytes of static RAM. The effective native
configuration and thread-stack reservations are identical. The footprint
and Xtensa stack-layout checks pass. During the two-core full-rate export
window the kernel heap peak was 32,552 bytes in both builds, and the PSRAM
heap peak changed from 292,344 to 292,328 bytes. The smallest measured
acquisition stack headroom was 21.8% for GNSS and 31.7% for IMU. Both
builds exceeded the existing single-core kernel heap gate on the two-core
profile. The ordinary coexistence profile passed the unchanged heap gates,
full-rate BLE export and PPP recovery, three checked restart cycles and
the stack-margin fault test. Its minimum GNSS and IMU stack headroom was
22.3% and 32.7%, respectively. Physical timing and stack margins still
require hardware qualification.

The CoreS3 GNSS profile uses 921,600 baud. Before configuring navigation
output, the UART owner probes the configured speed for 200 ms. If the probe
fails, it opens communication at the M9N factory speed of 38,400 baud,
requests the configured speed in receiver RAM, drains the old UART, switches
the local descriptor and verifies the new speed with a configuration readback.
The receiver retains the speed in RAM across acquisition sessions, and a power
cycle can return it to the factory speed. Receiver flash/BBR is untouched.
Each configuration transaction has a one-second deadline. The native drain
uses NuttX's bounded `tcdrain` before changing the descriptor speed.
The native RX FIFO interrupt threshold is 64 bytes to leave service time
before the 128-byte hardware FIFO fills.

Acquisition enables UART1 NAV-PVT every navigation epoch **in RAM only**. It
spaces NAV-SAT reports at least three seconds apart according to the UART
budget. A constrained link may supply only NAV-PVT quality fields. Acquisition
checks acknowledgements and rate readback, then restores the saved rates at
release or after failed setup. Configuration and restoration each have a
one-second deadline. A blocked transaction waits for the required UART
direction within that deadline. A blocked write waits for transmit space even
when unread bytes are queued. The receiver has exclusive use of the descriptor.
Uncertain restoration quarantines the receiver until reboot. UART1 needs UBX
input and output enabled.

A HAL-owned worker reads bounded UART chunks after descriptor readiness. IMU and
GNSS share the NuttX poll/pipe binding in `acquisition`. The GNSS provider
owns UART termios, receiver lifecycle and restoration.

On the dual-IMU CoreS3, the earlier 38,400-baud configuration transmitted a
100-byte NAV-PVT frame (8N1) in 26.04 ms. A physical 94-fix probe temporarily
set the ESP32-S3 RX FIFO interrupt threshold to eight bytes (previously 120).
The first eight
bytes reached the GNSS worker 34.02 ms after capture on average, implying
about 32 ms before transmission began. The last read occurred at 58.90 ms;
decoding and firmware submission took another 1.03 ms. The fusion inbox
added 0.66–1.11 ms on average across the two lanes. The receiver's internal
solution generation and output scheduling remain combined in the 32 ms
estimate. The diagnostic preserved the baud rate, navigation period and
tracker workload. Its measured capture-to-submit age was 50.7–84.6 ms.

At 921,600 baud a NAV-PVT frame takes 1.09 ms on the wire. Two physical
48-second dual-IMU tracker runs, the second with BLE enabled, measured 185
capture-timed fixes at 24.2–39.6 ms capture-to-submit (30.9 ms mean across
both runs). The GNSS worker saw 195 fixes, zero invalid frames and no
missing capture epochs after the initial PPS association. Both runs ended
and the second reopened at the verified configured baud. The test was stationary.

Reference: [M9 SPG4.04 interface description, UBX-21022436 R02](https://content.u-blox.com/sites/default/files/u-blox-M9-SPG-4.04_InterfaceDescription_UBX-21022436.pdf).

## Event-driven session

`Device::open(sink)` starts HAL-owned UART acquisition and delivers each normalized fix
through a bounded task-context sink. Services do not poll the receiver. The
worker waits on UART readiness and a cancellation pipe, parses fragmented input,
and never waits for measurement queue capacity. Full rejections are counted by
`dropped()`; terminal faults are retained in `join()` and retried with one pending
event. `request_stop()` wakes the wait; explicitly `join()` before treating the
resource as released. Drop requests cancellation without a hidden join.

Product builds derive the catalogue's additive `ubx` Cargo feature from the
profile. Direct Cargo qualification must enable it explicitly. Unbound builds
keep the named primary accessor and return `Unsupported` on acquisition.

## Optional aiding

An active session can transfer one `AidingHandle` through `Session::aiding()`.
The portable handle reports supported hint and artifact types and admits at most one request,
including its retained completion. Receivers without this capability return
`None`; ordinary acquisition is unchanged. The stream handle exposes the same client through
`gnss::stream::Handle::take_aiding()`. Use `gnss::aiding::TimeSample::into_aid`
to turn a qualified external UTC sample and a bounded exchange interval into
a time hint with its uncertainty bound. Applications choose the assistance
source and artifact storage. Motion Tracker owns its gateway protocol and cache.
Applications and services use these APIs without selecting a chip protocol.

The seed API accepts two inputs in `gnss::aiding`:

| Input | Required interpretation |
| --- | --- |
| `TimeAid` | Unix UTC milliseconds at `observed_at_us`, an error bound including source and receipt error, maximum age, and a clock-drift bound in ppm. |
| `PositionAid` | WGS84 latitude/longitude and **ellipsoid** altitude, a conservative 3D standard deviation in metres, maximum age, and a maximum displacement speed including vertical motion. |

Stamp observations with `gnss::monotonic_us()` in the current boot. Do not reuse
these stamps across a reboot or an unaccounted suspend. Time advances from that
observation and its uncertainty grows with drift. Position uncertainty grows
with elapsed time and the supplied speed bound; zero speed explicitly asserts
stationary operation through the allowed age. Provider confidence radii need a
documented conversion to the position contract. A `GnssFix` without
`altitude_m` cannot supply an ellipsoid altitude; do not silently substitute
zero. A receiver's own fix is not an independent external position seed.

The caller supplies validated estimates. The HAL does not acquire network
time, infer a position, persist hints, or add another clock service. Navigation's
`aiding::TimeSample` converts a causally fresh external UTC sample and local
request/response timing into a `TimeAid`. Motion Tracker uses this helper with
its [pinned relay source](../../app/motion-tracker/README.md#gnss-time-aiding-through-the-relay).
The caller chooses the source, records where observations came from, and checks
that they are independent.
In particular, delivery of a hint is not a new independent time or position
observation, and `Event::AidingReady` does not refresh navigation measurements.

```rust,ignore
use gnss::aiding::{Aid, AidingHandle, SubmitError, TimeAid};

fn seed_time(
    aiding: &mut AidingHandle,
    sample: TimeAid, // Supplied by a validated source with an honest error bound.
) -> Result<(), SubmitError> {
    aiding.try_submit(Aid::Time(sample))
}

// Take the handle once from session.aiding() and keep it in the coordinator,
// including when seed_time returns Busy or rejects an input. Reconcile it on
// AidingReady, other wakes, and a bounded caller deadline. Reading a completion
// frees the slot for the next hint.
if let Some(result) = aiding.try_completion() {
    // Handle the result for this handle's one pending request.
}
```

`try_submit` never waits for slot capacity. `Busy` means no admission; a request
that was admitted keeps its result until `try_completion` consumes it. Invalid,
expired, or unsupported inputs are rejected explicitly. A stop closes admission
and retires unfinished work; a handle from an old session cannot submit into a
replacement session. Dropping the handle alone does not cancel an admitted
request. Session stop/join remains the lifecycle boundary.

There is no request ID: the handle's one pending operation identifies its result.
The caller keeps any source/request context alongside that handle. Session
replacement creates separate ownership and completion state, so a late result
from an old handle cannot complete a request on the new one.

### Opaque assistance artifacts

The same handle accepts a complete `Artifact` through
`try_submit_artifact(artifact, current_time)`. An artifact carries an opaque
four-byte `FormatId`, a `Product`, and one owned `Box<[u8]>`. `Live` and
`Predicted` describe the assistance content; retrieval from storage does not
turn a live product into a predicted product. The HAL forwards the bytes and
format unchanged. Receiver-specific parsing, date selection, encoding, and
delivery remain below HAL in the receiver driver.

`Capabilities::artifact` describes one supported format, its supported products,
and a receiver admission limit in bytes. This limit is not a statement about
a service's maximum response size. Download providers, URLs, credentials,
cache policy, and records of where the data came from stay with callers and
their provider adapters. The HAL has no format registry or network request descriptor.

Supply a fresh `TimeAid` even for stored artifacts. The HAL checks its age at
submission and again when the owner claims the request; the receiver can apply
stricter validity requirements. A stored initial-time record does not become
current merely because the artifact is submitted again. Artifact compatibility
or transport completion does not establish absolute orbit validity, freshness,
coverage completeness, or improved navigation.

Every immediate admission failure returns `(SubmitError, Artifact)` with the
original payload allocation. Accepted submissions move that allocation through
the existing mailbox without copying it. Seeds and artifacts share one slot,
including the retained completion, so neither can overtake the other. The
receiver validates the entire artifact before sending its first byte. Once
admitted, the result uses the existing `try_completion` and session stop/join
rules; the payload is released by the existing owner/receiver lifecycle.

Seeds retain their one-second delivery budget. Artifacts have a thirty-second
delivery budget; these are operation deadlines, not orbital validity periods.
`Progress::WaitingUntil` lets a driver pace records using the existing poll wait.
The owner disables write readiness during that wait and wakes at the earlier of
the requested time and the transaction deadline. `Progress::WritingUntil` keeps
write readiness enabled while also waking at a driver's earlier write deadline,
so a quiet, unwritable UART cannot postpone a frame timeout. NAV and PPS processing, stop,
and the existing partial-write fault/quarantine rules continue to apply.

`AidingReady` is a best-effort notification through the existing bounded sink;
the completion itself is retained outside that queue. A coordinator must include
a bounded pending-request deadline in its existing wait and reconcile before
waiting again. This also covers callbacks that filter nonmeasurement events.
Optional rejection, expiry, or delivery timeout leaves acquisition running.
An actual UART failure or a truncated outbound frame can make the shared stream
unsafe and therefore follows the existing terminal-fault/quarantine path.

The M9 driver encodes `UBX-MGA-INI-TIME_UTC` and `UBX-MGA-INI-POS_LLH` into a
fixed 32-byte command buffer. Its existing UART owner advances nonblocking writes while
continuing NAV and PPS parsing. It checks freshness again at encoding, accounts
for clock drift, motion, encoding precision, and a conservative delivery window,
including earlier queued writes, and freezes a frame after its first byte is
written. The model assumes sole ownership of an unthrottled 8N1 UART at the
configured actual baud. The one-second transaction
budget deliberately makes this **coarse initialization**, not precision time
transfer. A physical UART timing qualification is still required to validate the
assumed transmit scheduling and serialization bound.

MGA replies identify a message subtype, not a unique submission. This first M9
implementation therefore reports a complete write as `Outcome::Unconfirmed` and
does not enable or depend on MGA acknowledgements. It cannot falsely confirm a
new seed using a delayed reply from an older session. The generic result contract
also permits `Accepted`, `Rejected`, `TimedOut`, and `Cancelled` for adapters that
can establish those outcomes. None implies a TTFF or navigation-accuracy gain.

There is no additional worker, timer thread, or mailbox allocation per request.
An artifact transfers the caller's existing bounded payload allocation. The
session uses its existing cancellation pipe for commands and adds one bounded
mailbox with a retained result. Write readiness is requested only while a frame
needs transmission; the normal wait also observes the transaction deadline.
The mailbox holds one state: empty, queued, active, or complete. The owner uses
the receiver's existing progress state, an operation deadline, and one combined
wake deadline; a slot retry is
needed only when claiming a queued request or publishing a completed result.
The shared wake and mailbox allocate bounded state at session setup even if
the caller does not use aiding. These heap objects are separate from linked
flash/static-RAM size. Old handles retain completion memory, not pipe descriptors,
after the session is dropped.

Follow-up scope is tracked in [GNSS aiding #491](https://github.com/yongkyuns/nxrs/issues/491):
additional connectivity providers and cache policy, then receiver
prediction/retention. Clock-source integration must coordinate with
[time synchronization #490](https://github.com/yongkyuns/nxrs/issues/490).
