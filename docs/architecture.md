# Architecture and source ownership

Use this reference to decide who owns behavior and where a change belongs. The [architecture guide](../website/guide/overview.md) is the shorter introduction; the tables and sections below give the implementation boundaries.

| Question | Read |
| --- | --- |
| Who owns product policy and reusable behavior? | [Applications](#applications) and [services](#services) |
| How do components wait, exchange events and stop? | [Event-driven communication](#event-driven-service-communication) |
| Who owns a device, its driver and its bus? | [HALs](#hal-one-crate-per-capability), [drivers](#providers-and-drivers) and [composition](static-device-composition.md) |
| Where are OS and board choices made? | [Platform composition](#platform-directory) and [build policy](#build-policy) |

The directories identify ownership. Apps can call a HAL or Rust `std` directly.
Each service, HAL and driver boundary should correspond to behavior or resources
that its callers can use independently.

The normative HAL/resource ownership rules are in
[hal-platform-architecture.md](hal-platform-architecture.md). Physical NuttX
device access, including the Rust `std` boundary and private device-control
glue, is defined in [NuttX device access from Rust](nuttx-device-access.md).
The [roadmap](architecture-and-roadmap.md) describes remaining migrations.

The [concurrency and event communication guide](concurrency-event-communication.md)
records the ownership, acquisition and typed-delivery requirements. Multi-queue
transport and target-specific performance retain explicit qualification
boundaries. The [std channel performance analysis](std-channel-performance.md)
explains the current evidence for the bounded single-inbox path.

<figure class="architecture-art">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="assets/nxrs-architecture-dark.svg">
    <img src="assets/nxrs-architecture.svg" alt="Platform profiles configure reusable Rust applications, services, capability HALs and chip drivers. Ordinary Rust std and peripheral-wrapper paths both lead to NuttX and the MCU." loading="lazy">
  </picture>
  <figcaption>Profiles select build-time configuration. Runtime code uses the interfaces appropriate to each operation. <a href="assets/nxrs-architecture.svg">Open SVG</a>.</figcaption>
</figure>

## Accepted device and build direction

The [declarative build and static device decision](static-device-composition.md)
records the accepted follow-up to composition v1. It is tracked in
[issue #246](https://github.com/yongkyuns/nxrs/issues/246). IMU and GNSS use
canonical instances with direct device accessors and aliases.

HAL crates retain runtime contracts/implementations, native ABI source and
declarative support metadata. Shared tooling in `tools/build-support` and the
controller in `tools/build` own configuration generation and native preparation,
with tooling-owned Cargo adapters selected by package manifests. Ordinary
additive Cargo features enable implementations, and profiles define physical
devices and aliases. See the [build reference](build-system.md) for the current
prepared-input and consumed-package boundaries.
Each active IMU or GNSS device has one canonical static opaque object
with private instance state and an exclusive acquisition lease. Multiple aliases
can refer to that same object; multiple devices can use the same implementation.

Applications and services continue to consume portable capability contracts.
Static dispatch remains possible, and runtime hardware detection is explicit
opt-in. The decision defines the source/build boundary, multiple-device
semantics, lifecycle guarantees and unresolved API/integration details. Its
[implementation sequence](peripheral-composition-plan.md#static-device-follow-up)
preserves existing qualification gates while replacing obsolete emitter checks.

## Applications

Each production firmware image selects exactly one app. An app owns an ordinary
handwritten Rust `main()`. It constructs capabilities and services, connects
their typed endpoints, coordinates startup and shutdown, and owns product-specific
workflows and policy. At runtime, connected capabilities exchange data, status
and requests directly. The app handles events when it owns the decision or is a
consumer, such as rendering a product screen.

An application may also expose a reusable composition library, such as
`app/home-cam`; the selected firmware binary owns the final `main()`.
Application code may use ordinary Rust `std` facilities. Portability does not
require every application composition to be `no_std`. APIs and shared HAL
behavior follow the stricter implementation boundaries in the normative HAL
document, with platform selection confined to wiring and factories.

An application normally composes reusable services, and those services consume
capability HAL interfaces. Each dependency remains an ordinary Cargo dependency.

Applications and services are both portable layers. An app may access a
capability facade or API directly when the app itself is the natural
owner/consumer and introducing a service would not add a useful boundary.

What portable code must not do is select the concrete realization: physical
sensor model, mock/native/NuttX provider module, device driver, bus instance,
address, IRQ, or other platform-specific resource.

app/event-demo follows this rule. Its main creates ImuService,
GnssService and FusionService without naming any IMU/GNSS implementation.

app/dual-imu-demo is a separate ordinary firmware image that reuses the same
navigation services but creates two ImuService/FusionService pipelines. The two
service-owned IMU acquisitions are independent; app instances do not require a
global resource registry or application-defined HAL instance IDs.

`app/home-cam` is the home-monitoring product. It acquires camera and radio
capabilities through their HAL APIs and composes streaming, detection,
enrollment and update services. The retired replay demo is no longer an app;
its camera recording and packet summary fixtures live in `tests/camera-support`.
App and service code has no OS or board knowledge. Apps select named IMUs
through the portable device catalogue; services receive those references.
HAL factories own admission and acquisition, including typed `Unsupported`
results when unbound. Platform build/configuration code accepts an entry as
input without naming a particular application.

There is no platform launcher, app registry, mandatory App trait, registration
macro or service-graph configuration language.

## Services

A service owns reusable system behavior with a distinct lifecycle or protocol,
such as alert policy or multipart streaming. Keep its state, lifecycle and
policy together. Expose the smallest typed API that callers need to configure it,
connect its inputs and outputs, and manage its lifetime. Prefer synchronous
execution when the caller can provide progress. An independently scheduled
service owns its wait and bounded event admission.

The HAL owns the full device lifecycle. Its implementation can wait on
readiness, run an acquisition loop, apply resource-level retry policy and
join workers before releasing the device. The caller still owns product
decisions such as which service to run, what credentials to use and where to
send the resulting data.

The navigation services are the first implementation of this rule:

| Service construction | Acquired resource | Lifetime owner |
| --- | --- | --- |
| `imu.start_on(composition::imu::primary_imu())` | HAL IMU acquisition | The service owner retains the session through shutdown and join |
| `gnss.start_on(composition::gnss::primary_gnss())` | HAL GNSS acquisition | The service owner retains the session through shutdown and join |

Their public constructors contain only service configuration and service
connections.

### Service boundaries and footprint

Prefer the simplest design that meets the intended behavior, resource limits and
reliability requirements. Apply this principle to all production layers. Reuse,
simplify or remove existing code before adding an abstraction, state, worker,
queue or dependency. Added machinery needs a current requirement, concrete
failure mode or measured constraint; explain why the simpler design cannot meet
it. Future flexibility alone is insufficient. Keep validation, recovery and
lifecycle guarantees required by the contract when simplifying an implementation.

Start with the owner and its callers. Keep adjacent behavior in modules within
that owner. Extract a crate when the contract has an independent lifecycle,
protocol, or set of consumers. Device readiness, buffering and stop belong
with acquisition. Reusable policy with independent inputs and outputs belongs
in a service. Product-only behavior belongs in the app, and ordinary I/O uses
Rust `std` directly.

Keep a service's lifecycle, policy and versioned protocol together when they
describe the same capability. Reuse domain types with identical semantics.
Expose a protocol module independently when a peer only needs to encode or
validate messages. The stream service's wire module defines the multipart A/V
contract, so gateway ingest can read it with the camera-side server disabled.

`camera::capture::Session` owns frame validation, fixed history and stop.
`wifi::Reconnector` owns station retry and rejoin; its caller supplies credentials
and drives polling. Home-cam composes those APIs with streaming and detection.
Motion Tracker's `communications` module owns the BLE and cellular sessions and
their common bounded publisher. The cellular HAL owns PPP redial and publishes
link changes. Communications owns collector TCP/TLS recovery and the product's
cellular summary budget. Full-rate export stays on BLE. Map tiles use BLE or an
unmetered IP relay on a build without cellular. Navigation
publishes measurements and terminal faults to shared observation readers.
Motion Tracker's single entry point requires a primary IMU and GNSS. The
selected profile supplies processing capabilities and any optional display,
touch or secondary IMU. The camera qualification's
recording and packet-summary adapters live with that fixture. Network data paths
use `std::net`.

Keep OS adapters in their owning capability HAL, and keep adapters used only
for qualification under `tests/`. Reserve the root `platform/` tree for profiles,
BSP inputs and device composition. The architecture audit rejects dependencies
from platform packages to services, including optional and target-specific
edges. Service diagnostics use the existing `probe` feature when the normal
product path has no diagnostic consumer.

Use the fewest threads needed to meet blocking, timing and isolation requirements.
Reuse existing execution owners when they can meet those requirements. A worker
needs an independent progress requirement, such as a blocking device or network
wait that would stall another owner. Fix blocking, contention and overload in the
work or handoff that causes them. Ad hoc priority changes to compensate for those
problems are prohibited. Set priorities only as part of an explicit scheduling
policy and qualify it under load on the target.

New workers, queues, retained frames, stack reservations and allocations need
a concrete execution or ownership reason and a bounded budget. Measure the
representative consumer in its intended release configuration against a matched
baseline: the same target, profile, toolchain, optimization and diagnostic
settings, with only the change under evaluation varied. If no product consumes
the capability yet, use a minimal consumer that exercises its required API and
state that limit. Keep behavioral qualification fixtures and their instrumentation
cost separate from production footprint claims.

Report linked sections, unpadded image and static RAM separately from runtime
heap, task stacks and queued payloads. Investigate material or unexplained growth
using linker maps and symbols, including inlined code and newly linked runtime
support. Attribute the cost, simplify avoidable overhead and justify what remains
against the required behavior before accepting it. Source line count alone does
not establish firmware cost or design quality.

The [ESP32-S3 QEMU workflow](../.github/workflows/nuttx-qemu.yml)
checks linked flash, the unpadded image and static RAM on its existing tracker
builds. See [memory and image size](rust-std-footprint.md) for the accounting
and the difference between linked and measured runtime memory.

### Time synchronization ownership

[`service/time-sync`](../service/time-sync/README.md) owns reusable UTC
discipline separately from navigation or connectivity. A
`Controller<C, N>` receives one `time::Control` and retains exactly `N` source
slots. It creates no worker, queue or heap allocation. The caller admits trusted
sources, correlates each UTC observation with its local `Instant`, and drives
`observe` and `poll` from an existing execution owner. The caller schedules
source refresh from `refresh_at`, clock readback from `check_at`, and its own
acquisition retries. A status describes its recorded check time and needs another
poll to establish current quality.

The controller owns uncertainty accounting, selection, bounded slew and
readback. An unknown startup clock permits one intentional seed step; preserving
an existing clock does not certify its UTC accuracy. Later corrections that
cannot be slewed within policy report `StepRequired`. Suspending invalidates
observations; pending adjustment must be cancelled successfully before sleep.
After OS/BSP clock restoration, resuming establishes a new observation epoch.
A reset requires a new controller, and `Instant` must not be persisted across it.

GNSS reports UTC independently of position through its existing acquisition session.
The navigation observation callback exposes that report and its original
receipt `Instant`, without another worker or retained reader. Position and
satellite health remain independent of time reports. Receiver accuracy is an
estimate; a source adapter must establish provenance and a bounded association
between receiver UTC and local `Instant` before admitting it to the controller.
In particular, time supplied to a receiver as aiding cannot be counted again
as fresh independent evidence. See [GNSS receiver time](../hal/gnss/README.md#receiver-time).

The service's `ntp::Query` owns one bounded exchange over a caller-supplied
`std::net::UdpSocket`. It uses a supplied era pivot to bootstrap unknown wall
time, retains the starting controller epoch, and returns a UTC observation with
conservative round-trip uncertainty. Each nonblocking poll handles at most one
datagram. The existing owner supplies the network polling cadence, timeout,
server trust, rate-limit response and retry policy; dropping the query cancels
it on disconnect or sleep. Its deadline is an expiry, not socket readiness.
This adds no HAL, worker, queue or dependency. Plain NTP peer/nonce validation is
not authentication, and the source explicitly refuses unsupported leap handling.
See the [NTP contract](../service/time-sync/README.md#acquire-a-bounded-ntp-sample)
and its [qualification](../tests/nuttx-std/time-sync/ntp/README.md). The selected
cellular transport additionally needs the
[raw TUN progress contract](../tests/nuttx-std/udp-progress/README.md): a fixed
UDP write pool and cancellation without transmit-drain waits keep acquisition
suitable for the existing communications owner.

[`hal/time`](../hal/time/README.md) supplies mutation controls;
`hal/rtc` retains direct hardware-clock access. RTC writes that also change OS
time must share the synchronization owner's lifecycle. Product activation,
GNSS timestamp correlation and physical sleep qualification
remain follow-up work; the standalone
[qualification fixture](../tests/nuttx-std/time-sync/README.md) defines the
current evidence scope.

### Camera inference

`hal/detector` owns the portable detector API, models and platform-specific
execution. `service/detection` consumes that one HAL. Its `Session` owns bounded
inference scheduling, alert policy, event history and metadata publication.
Home-cam supplies captured JPEGs and forwards the metadata through the stream
service. The gateway uses the detection service's optional `wire` module with
inference disabled.

<figure class="architecture-art">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="assets/nxrs-camera-pipeline-dark.svg">
    <img src="assets/nxrs-camera-pipeline.svg" alt="The camera capture session supplies streaming while a separate bounded worker owns one JPEG for detector execution. Monitor converts results into typed state and events." loading="lazy">
  </picture>
  <figcaption>Streaming and inference have independent progress. One owned frame bounds the inference path; capture buffers are not borrowed across worker execution. <a href="assets/nxrs-camera-pipeline.svg">Open SVG</a>.</figcaption>
</figure>

The worker has exactly one reusable owned JPEG, including queued/returned work.
It never borrows DMA/history storage across a camera poll. An occupied worker
rejects excess offers; after completion the owner can submit its latest frame.
This is an intentional low-rate analysis path, not a frame queue or a claim
that every video frame is inferred. Streaming continues without a viewer,
during network loss, and when inference fails.

Ordinary Rust threads and a one-slot mutex/condition-variable mailbox implement
execution. The owner only tries the mailbox lock and skips contention; it never
spins on a partially published slot owned by a lower-priority worker. Product wiring supplies
sample interval, stack capacity and an initializer for execution constraints.
The NuttX qualification fixture sets a lower worker priority through a scalar
target-header scheduler call; shared algorithms have no platform branch.
Shutdown closes admission, finishes the bounded current inference and joins;
worker failure remains observable. Restart requires attaching a fresh detection session.

The monitor requires repeated evidence and applies score hysteresis. Freshness
uses the camera owner's monotonic clock; expired or failed results become
unavailable. A clear scene requires valid model evidence. The detection session
keeps eight local typed events with sequence IDs. No detection listener, notification,
footage retention or external disclosure is started implicitly.

The optional VWW model uses Rust MicroFlow kernels; PICO reuses the same Rust
JPEG decoder and runs ESP-DL numerical operators behind the detector HAL. Model
selection and CPU-specific compute remain below that common API. Rust owns PICO
confidence/box decoding and bounded NMS. SDK code starts no tasks.
The reviewed runtime correction is tracked under `upstream/microflow`;
model identity and licenses are beside the weights. See
[detection qualification](../service/detection/README.md) for exact bounds,
reproduction steps, sample accuracy, physical FPS and remaining limitations.

## Event-driven service communication

Connect producers directly to the typed input of each intended consumer. The
composition root injects a sender or a narrow sink, so the producer can publish
without depending on a peer's private state or knowing its concrete implementation.
Use bounded task-context delivery with explicit overload and terminal-state
semantics. Keep synchronous processing inside its execution owner. The
[communication guide](concurrency-event-communication.md) defines provider
acquisition, admission and lifecycle requirements, including separate queues
where an owner needs independent capacity for different event classes.

The event-demo services use a **single-owner, single-inbox, run-to-completion**
execution model built on Rust `std` synchronization primitives. Services that
need independent admission capacity can use multiple bounded queues with one
logical blocking selection point, as described in the communication guide.

The simple single-inbox owner is:

<figure class="architecture-art">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="assets/nxrs-owner-event-loop-dark.svg">
    <img src="assets/nxrs-owner-event-loop.svg" alt="Many producers share one bounded typed inbox. One owner waits, processes an event synchronously and submits bounded outputs before returning to the same wait." loading="lazy">
  </picture>
  <figcaption>Cloned senders share capacity; the receiver and mutable state belong to one owner. <a href="assets/nxrs-owner-event-loop.svg">Open SVG</a>.</figcaption>
</figure>

`shared/messaging` owns generic typed delivery and rejection results. Its
`channels` feature, enabled by default, adds a thin ownership wrapper around
`std::sync::mpsc::sync_channel`:

- `Sender<E>` is cloneable so any number of producers can fan into one
  entity;
- `Inbox<E>` is intentionally not cloneable, so one execution owner
  serializes state changes;
- every inbox has an explicit finite capacity;
- `wait(Option<Duration>)` is the canonical owner wait operation and maps
  directly to std `recv` / `recv_timeout` semantics;
- `send`, `try_send`, and `try_recv` remain available with their ordinary
  std semantics.

This is not an actor framework, service registry, executor, or global event bus.
Each service keeps its event enum private and exposes narrow typed endpoints or
domain methods.

For example, Fusion has one private event type:

<figure class="architecture-art">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="assets/nxrs-event-communication-dark.svg">
    <img src="assets/nxrs-event-communication.svg" alt="IMU, GNSS and lifecycle inputs share one sixteen-slot fusion inbox. The fusion owner waits, handles one event and returns to its wait with private state." loading="lazy">
  </picture>
  <figcaption>The navigation demo uses the default sixteen-slot fusion inbox. Source-specific input types map into its private event enum. <a href="assets/nxrs-event-communication.svg">Open SVG</a>.</figcaption>
</figure>

`ImuInput` and `GnssInput` are typed public endpoints, but both wrap clones
of the same private Fusion event sender. Fusion therefore never has to select
between several receivers.

### One wait point

Every active service should normally have exactly one logical blocking wait
point in its owner loop.

The owner always calls the same operation:

| Owner wait | Wake condition |
| --- | --- |
| `inbox.wait(None)` | Input or channel closure; no internal deadline |
| `inbox.wait(Some(time_until_deadline))` | Input, channel closure or the current deadline |

The wrapper uses std `recv` or `recv_timeout` underneath. An owner with an
internal deadline can handle timeout expiry through its normal dispatch logic.
The current IMU, GNSS and Fusion service loops use `inbox.wait(None)`; hardware
readiness and acquisition deadlines belong to their HAL providers, not service
polling timers.

Device readiness, callbacks and IRQ notifications are adapted by the HAL before
typed delivery wakes the service owner. They must not mutate service state from
a second execution context. Platform-specific readiness and cancellation remain
below the portable service boundary.

### Run to completion

Once an event has been dequeued, the owner handles that event completely before
receiving the next event.

The handler may:

- mutate its private service state;
- call ordinary synchronous helper modules it owns;
- perform bounded local/HAL work;
- enqueue zero or more downstream events;
- update counters and deadlines.

An active-service handler should **not synchronously wait for another active
service**. A peer interaction that requires a later result should be expressed
as a request event followed by a later completion/reply event. This avoids
wait-for cycles and keeps every owner responsive to its own inbox.

Top-level application/control code may use acknowledged synchronous methods such
as `imu.pause()` or `imu.status()`; those methods enqueue a command event and
wait on a one-shot reply. The receiving service still processes that command at
its one wait point. Do not use the same blocking request/reply pattern from one
active service's event handler without an explicit deadlock/timing analysis.

### Bounded communication and overload

All active-service inboxes are bounded.

Run-to-completion handlers should normally use non-blocking `try_send` when
emitting data to another active service. The receiving service contract defines
what a full inbox means: drop-new, replace-stale, report overrun, or another
explicit bounded policy.

Blocking `send` is reserved for paths where waiting for admission is known to
be safe, such as top-level lifecycle/control code. A handler must not acquire an
unbounded dependency on downstream progress merely to publish data.

Different traffic classes may intentionally use different policies. High-rate
IMU samples can be dropped and counted when Fusion is saturated; shutdown or
configuration control generally requires a reliable path. Reliability does not
mean introducing an unbounded queue.

### Ordering and determinism

A single inbox gives one serialized mutation order for each service. Per-producer
message order follows the underlying std channel semantics, but semantically
independent producers may race.

If cross-source ordering matters, the protocol must encode the required ordering
using timestamps, sequence numbers, generations, priorities, or another explicit
domain rule. Sensor fusion in particular must not equate host-thread arrival
order with measurement-time order.

Determinism therefore comes from:

- one owner of mutable service state;
- one bounded inbox;
- one wait point;
- run-to-completion handlers;
- explicit message ordering semantics where needed;
- explicit overload behavior.

It does not come from assuming that the OS will schedule concurrent producers in
a repeatable global order.

### Synchronous code remains synchronous

Not every module is an active entity. Processing stages that share one ownership
and execution context should use ordinary Rust function calls rather than
channels. Message passing is for crossing an independently scheduled ownership
boundary, not for turning every type into an actor.

### Shared memory for bulk data

Use typed events by default. When large frames or buffers make event transfer or
copying expensive, first consider handing off ownership of a bounded buffer.
Use shared memory where a measured or clear resource constraint warrants it.
Define capacity, write ownership, reader lifetime and replacement policy. Use a
qualified mutex or another suitable synchronization primitive, publish complete
state before sending a small event or wake signal, and keep rendering, I/O and
other long work outside the critical section. Time-sensitive paths need bounded
contention and must avoid spinning behind a preempted owner. A display can
coalesce updates and draw the latest published frame. A consumer that needs every
sample defines its own bounded delivery and loss contract.

## HAL: one crate per capability

`hal/` is Nxrs's hardware/platform abstraction layer, but provider selection
is not centralized in a global HAL package.

Each capability is one Cargo crate. Its package name is `nxrs-<capability>`;
Rust code imports its root namespace (`imu`, `camera`, and so on). The root
reexports the contract and the selected provider's public types. Provider
implementation modules remain private.

| Path inside `hal/<capability>/` | Responsibility |
| --- | --- |
| `Cargo.toml` | Capability package and declared dependencies |
| `src/api.rs` | Portable capability contract |
| `src/platform/<provider>/` | Private Rust provider implementation |
| `src/platform/<provider>/ffi/` | Provider-owned target ABI glue, only when needed |

Portable app/service code depends on capability crates, not split API or
implementation packages. HAL roots own provider selection and expose no
provider module as a public namespace.

| Consumer | Public Rust namespace | Cargo package | Implementation |
| --- | --- | --- | --- |
| `ImuService` | `imu` | `nxrs-imu` | Private provider selected by the profile |
| `app/home-cam` | `camera` | `nxrs-camera` | Private provider selected by the profile |
| `app/home-cam` | `settings` | `nxrs-settings` | Settings storage for Wi-Fi and gateway enrollment, backed by NuttX named records |

IMU, GNSS and audio use `shared/acquisition` internally to start, wake and join
workers. Their HALs own sample delivery, overload behavior and resource cleanup.
Applications work with the capability's session or stream.

For host/test Cargo invocations, one `NXRS_PLATFORM` value selects the profile's
provider bindings. NuttX builds use `cargo nxrs build`, which supplies the
validated `NXRS_RESOLVED_PROFILE` receipt and prepared native inputs. For example,
`linux`, `macos` and `windows` select their OS providers. File replay and
recording are additive Cargo features. IP sockets use standard Rust APIs.
`mock` selects mock IMU and GNSS; `host-imu` selects only a mock IMU. `std` is an environment, not a platform. The NuttX
profiles bind only capabilities with an implemented NuttX provider. There is
no provider Cargo feature, no global `nxrs-hal` or `hal/platform` package, and
no giant `Hal` object.

Without a selected profile or resolved-profile receipt, portable contracts still
compile and no mock is selected implicitly. Acquisition reports its documented
unavailable result when no implementation is bound.

Ordinary time reads and waits use Rust std directly where qualified.
`hal/time` supplies the system-clock mutation controls absent from std;
sensor timestamp domains remain explicit device/data contracts.

## Providers and drivers

A provider implements one capability. It may use repository-owned protocol
drivers, OS support, or pinned upstream NuttX drivers.

For a physical NuttX capability, the provider itself remains the Rust
implementation. Use qualified Rust `std` file/I/O/socket facilities directly
for ordinary descriptor operations. Device-specific controls such as NuttX
`ioctl` requests stay private to that provider and use only the minimum
target-header/ABI glue required. Do not add a generic POSIX/device translation
layer between the Rust HAL and NuttX. See
[NuttX device access from Rust](nuttx-device-access.md).

Concrete device identity belongs in the capability provider and deployment
configuration. BMI270, LSM6DSO, u-blox model selection, I2C/SPI/UART instances,
addresses, and IRQs must not appear in application or portable service policy.

Repository-owned low-level protocols belong in `driver/`. Existing physical
NuttX drivers can remain under `external/nuttx` when reused directly.

The [peripheral composition architecture](peripheral-composition.md) makes chip
drivers reusable through existing Rust resource traits. Sensor-specific HAL
modules translate into the capability API. OS factories construct them from
resolved device and resource bindings. Profiles and explicit overlays select
instances and aliases. The [implementation plan](peripheral-composition-plan.md)
records the stages and the separate requirements for host validation, target
cross-linking, and physical qualification.

## platform/ directory

`platform/` owns product profiles and concrete device composition:

- `platform/<family>/` contains product profiles, while `platform/nuttx/` contains
  BSP resource mappings and selected linker inputs;
- the composition crate supplies portable named devices and concrete resource
  construction;
- host orchestration and Cargo adapters live under `tools/`;
- platform code does not construct services or run the application through a
  second launcher.

Changes to dependency sources live separately in `upstream/`, grouped by
dependency with their patches, revision pins and provenance. `external/`
remains the pinned upstream source; builds apply patches to archived copies.
See [upstream patchsets](upstream-patchsets.md) for the active series and
optional proposals.

The Cargo firmware frontend combines these inputs through
`cargo nxrs build --app <app> --platform <platform>`:

| Build input | Supplies |
| --- | --- |
| Application Cargo metadata | Firmware entry and application requirements |
| One product platform | Target, board, OS and capability-provider bindings |

The selected product platform supplies capability-provider bindings and
execution target/board/OS facts, while `main()` remains the source of service
topology. There is no separate checked-in deployment graph.

## Enforced production dependencies

tools/check-architecture.py inspects Cargo metadata without a platform filter,
so optional, target-conditional and build edges cannot evade layer rules.

| Source | Permitted production dependencies |
| --- | --- |
| app | services, capability facades/APIs, portable device catalogue and shared libraries |
| service | services, capability facades/APIs and shared libraries |
| HAL capability crate | its contract, private selected provider, required drivers/support and shared libraries |
| driver | APIs, lower drivers and shared libraries |
| platform composition crate | HALs, drivers and shared libraries |
| host build tooling | shared build-support packages |
| tests | production layers as required |

New apps may use portable HAL capability facades/APIs when justified, but cannot
depend directly on concrete providers. In particular, app/event-demo cannot
regain configured-imu/configured-gnss aliases that bypass the capability crate
roots.

HAL contracts and portable service behavior use safe Rust. HALs and peripheral
drivers may use `std`; portability depends on clean OS and resource boundaries,
not a blanket `no_std` requirement. Core-only qualification applies to packages
that intentionally support it. Native ABI glue remains private to its owner.
App binaries own safe handwritten `main()` functions.

The root workspace explicitly lists its members and host-oriented default
members. Target-only qualification packages stay outside that default set.
Standalone tutorial and external application workspaces retain their own
manifests and lockfiles.

## Event-demo boundary

app/event-demo is the reference implementation for the target architecture.

Its production graph is:

| Dependency boundary | Consumer and selected dependency |
| --- | --- |
| Application composition | `app/event-demo` uses navigation services |
| Portable device access | Navigation services use `nxrs-imu` and `nxrs-gnss` |
| Acquisition implementation | Each capability uses its build-selected provider |

With `NXRS_PLATFORM=mock`, ImuService and GnssService acquire synthetic
providers internally. The app source and manifest do not know that.

Service tests exercise explicit mock providers and test-only session injection
for controlled lifecycle failures. The private `start_with_test_device` helpers
in the navigation services keep those injected sessions out of production
construction. Production applications acquire their selected devices through
the same public service lifecycle.

The same app/service graph is qualified on:

- native host execution;
- ESP32-S3 NuttX/QEMU;
- MPS2 AN521 ARMv8-M/Cortex-M33 NuttX/QEMU;
- Raspberry Pi Pico 2 board build/link/ABI.

Those deployments currently bind mock IMU/GNSS implementations, so they establish
software portability rather than physical IMU/GNSS behavior.

See [event-driven-demo.md](event-driven-demo.md).

## Multi-app and multi-instance proof

There are now two distinct ordinary application binaries using
`nxrs-navigation-services`:

| Application | Constructed services |
| --- | --- |
| `app/event-demo` | IMU, GNSS and fusion |
| `app/dual-imu-demo` | Two independent IMU and fusion pipelines |

Neither app depends on the other. The architecture checker continues to reject
app-to-app production dependencies.

The dual-IMU app proves that a capability may supply more than one resource
instance when its selected provider supports that operation. The app passes
`composition::imu::primary_imu()` and `composition::imu::secondary()`
to `ImuService::start_on`;
each service owns an exclusive session for its selected device. Starting two
services on the same device returns Busy. Pausing one does not affect the other.

The `host-imu` profile selects the scripted two-device mock IMU fixture; GNSS stays
unbound. The event demo uses `mock`, which binds mock IMU and GNSS. Starting
the dual app without an IMU binding is required to fail Unsupported, so no
implicit mock fallback hides an unsupported image.

The existing event-demo Cargo firmware builds separately prove that one
unchanged app/service graph builds/runs against several product-platform
profiles.

## Camera stack

The camera/recording/telemetry services remain generic over their capability
contracts. `tests/camera-support` composes them for native, NuttX and browser
qualification; no production package depends on that helper. Native tests use
explicit replay, directory recording and UDP APIs, independently of hardware
admission. See [native qualification](native-backend.md).

Product-level camera integration belongs to `app/home-cam`, which owns the
streaming and monitoring lifecycle. Replay qualification does not establish
physical capture or radio behavior.

## Build policy

Use Cargo, NuttX Kconfig/menuconfig, board definitions and focused scripts.

Configuration chooses:

- application binary;
- one product platform;
- application command/resource settings.

The product platform owns HAL bindings, execution target/board, and
target-specific configuration. Firmware builds select it through the frontend's
`--platform` or `--profile` argument; host/test Cargo invocations use
`NXRS_PLATFORM`. Declare required capabilities so the build rejects profiles
that omit them. Use the same app entry point across profiles. Activate optional
hardware-backed behavior when the portable capability API reports support.
Handle an unbound or unsupported capability through that API and surface actual
initialization failures according to product policy.

Cargo manifests declare dependencies. Profiles select hardware, providers and
hardware-dependent build inputs. Keep Cargo features to a minimum. Use additive
features for independently useful formats, algorithms, driver implementations
or diagnostics within their owning crate. Derive product-controlled
implementation features from the profile. App features must never select
hardware or product build dependencies.

Handwritten Rust chooses service topology.

Do not add a generated app manifest, platform launcher, runtime device registry,
generic actor framework, compulsory executor, or xtask merely to represent this
architecture.
