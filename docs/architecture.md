# Architecture and source ownership

Adding a sensor can involve board wiring, the chip protocol, and the application
that uses its measurements. Putting those decisions in the right places makes it
possible to change one without rewriting the others. Use this reference to
find the owner and the contract a change must preserve. The
[architecture guide](../website/guide/overview.md) introduces the layers through
a small application.

| Question | Read |
| --- | --- |
| What execution requirements must every design preserve? | [Embedded execution requirements](#embedded-execution-requirements) |
| Who owns product policy and reusable behavior? | [Applications](#applications) and [services](#services) |
| How do components wait, exchange events and stop? | [Event-driven communication](#event-driven-service-communication) |
| Which layers handle sockets, peripherals, files, and threads? | [Worked paths through the stack](../website/guide/overview.md#follow-common-operations-through-the-system) |
| Who owns a device, its driver and its bus? | [HALs](#hal-one-crate-per-capability), [drivers](#providers-and-drivers) and [composition](static-device-composition.md) |
| Where are OS and board choices made? | [Platform composition](#platform-directory) and [build policy](#build-policy) |

The directories identify ownership. Apps can call a HAL or Rust `std` directly.
HALs own managed device capabilities. The `os/` crate owns clock control, scheduling, memory placement and native system logging beyond Rust std. TLS and SSH are shared protocol libraries. The logging service exposes native RAM-log access. Media recording
uses Rust files and belongs to its own service, independent of the hardware
profile. The existing `[hal]` bindings independently admit the OS clock, scheduling and logging operations; the selected NuttX adapter is shared.

Each service, HAL and driver boundary should correspond to behavior or resources
that its callers can use independently.

The normative HAL/resource ownership rules are in
[hal-platform-architecture.md](hal-platform-architecture.md). Physical NuttX
device access, including the Rust `std` boundary and private device-control
glue, is defined in [NuttX device access from Rust](nuttx-device-access.md).
The [design history](architecture-and-roadmap.md) links the original migration plan.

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

## Embedded execution requirements

NXRS runs on embedded devices. Reliable and predictable behavior, high
performance, and low latency are hard requirements. Implementation convenience
does not justify compromising them. Keep the design small while preserving
ownership, recovery and the resource bounds needed to meet those requirements.

Qualify the complete affected operation, including argument evaluation,
initialization, first use, normal dispatch, overload, faults, recovery and
teardown. Include Rust and native heap access, stack frames, locks, scheduling,
I/O and user-defined callbacks or formatters. A fixed output buffer alone does
not bound the work performed before or while filling it. Average throughput
does not establish worst-case response time.

Deadline-sensitive paths reserve and reuse bounded storage, define capacity
exhaustion and cancellation, and use qualified synchronization. Apply the
[memory and blocking requirements](concurrency-event-communication.md#memory-budgets-for-deadline-sensitive-work)
at the owning capability. Error construction and retention must preserve useful
typed causes without avoidable heap allocation. Do not convert a concrete
failure into a formatted `String` or boxed custom `io::Error` merely for
convenient propagation. Moving an existing `io::Error` preserves its original
cause; it does not make that cause's formatting or destruction allocation-free.

Keep normal diagnostics separate from fatal reporting. `format_args!` and a
fixed `fmt::Write` sink can avoid output allocation, but arbitrary `Display`,
`Debug` or `defmt::Format` implementations still execute ordinary code. Neither
`defmt`, `panic = "abort"`, nor a custom panic hook establishes an allocation-free
or bounded crash path. Panic, OOM and ISR reporting require their own qualified
resource and output behavior. A fatal path must not depend on successfully
acquiring the resource whose failure it is reporting.
See the [NuttX retained crash reporting](nuttx-memory-qualification.md#retained-crash-reporting)
contract and fault-injection test for qualified native reset paths.

A Rust worker's explicit stack reservation belongs to its owning HAL, service
or application. Use the standard thread builder or shared acquisition helper.
Share measured embedded defaults across targets with the same execution path. Model-specific
requirements and differences in native ABI remain with the component that
needs them. Profiles describe hardware and native application entry
configuration. Ordinary Rust worker stacks require no generated configuration.
Measure peak usage during representative operation, including faults and
recovery. Use the existing 20% warning and 15% minimum headroom checks.

An owner that executes native I/O on a worker must keep the caller's retirement
wait bounded, even when the native operation stalls. Cancel explicitly and
observe completion before releasing descriptors, callback state, buffers or
admission. If completion cannot be established, retain those resources until
the owner retires them or a device reset restores quiescence. Drop requests
cancellation without joining a potentially stalled native owner. Synchronous
native APIs use ordinary lifetime-based cleanup and document the blocking
behavior accepted by their caller.

Record budgets and acceptance evidence with the component. Distinguish startup
from first use and steady state; include fault and cleanup cases. Use the
existing allocation and scheduling fixtures, and compare full production
images with matched build settings when changing footprint. Report loaded
flash and static RAM separately from heap, stack and latency. Source inspection,
host tests, target builds and physical measurements establish different things;
state remaining qualification explicitly and do not treat missing evidence as
an acceptance result.

The [formatting and failure-path investigation](history/2026-11-29-formatting-failure-paths.md)
records the findings behind this requirement and the first focused hardening.
[Issue #524](https://github.com/yongkyuns/nxrs/issues/524) tracks its remaining
qualification; the concurrency qualification remains in
[issue #443](https://github.com/yongkyuns/nxrs/issues/443).

### Test firmware with emulated devices

The [firmware test coverage matrix](test-coverage.md) maps the driver, HAL,
service and application inventory to CI fixtures and physical qualification.

Run production code on the target with controlled device inputs when a host test
cannot show whether the firmware meets its timing or memory budget. Choose the
device boundary based on the path the test needs to exercise.

- **Capability boundary.** Use the normal build and a test profile or overlay
  to bind emulated devices through the existing typed APIs. Keep application
  composition, worker lifetimes and resource checks on the ordinary paths.
  Motion Tracker's [recorded playback](../tools/sensor-playback.md) supplies
  IMU and GNSS through their normal sessions on CoreS3. It exercises the tracker
  and estimator above those interfaces.
- **Controller boundary.** A test executable can link the production controller
  and provide its device interface where the complete app is outside the test's
  scope. Microduck's [processor-in-the-loop fixture](../tests/microduck-pil/README.md)
  passes observations and targets between a CoreS3 controller and a host model.
- **Bus boundary.** To cover the real driver or native I/O, emulate the device
  behind its bus protocol. Microduck's [QEMU UART peer](../tests/microduck-dynamixel/README.md#close-the-loop-with-mujoco)
  exercises packet parsing, request/reply deadlines and recovery.

Execution environment and device boundary are separate choices. CPU instruction
emulation executes a target image on a modeled MCU. NuttX SIM compiles the
kernel and firmware for a host runtime while retaining the NuttX device and
POSIX interfaces. Both can use the same device models at a lower-half
interface or an attached peer at a bus protocol boundary. A capability fixture
can instead supply typed measurements on either runtime or on physical hardware.
Keep model state and protocol behavior reusable, with native registration,
virtual clocks and host transport adapters specific to their execution
environment. A profile or fixture connects them without changing the
application's HAL contracts.

Use native NuttX SIM for repeatable firmware behavior through the kernel and
native device interfaces. Choose instruction-level software-in-the-loop (SIL),
with Renode or QEMU, for
MCU-specific register, interrupt and DMA behavior when the target SoC and relevant peripheral models
are available. Otherwise record the missing model and qualify the driver on
hardware. CPU proxies and NuttX SIM qualify only the paths they actually execute.
For instruction-level tests, extend the actual board profile when the emulator
models that board. Apply fixture overlays for resources the emulator supplies at
the lowest supported boundary. When a different board serves as a CPU proxy,
use that board's profile and share the product's device declarations through
overlays. For example, the DevKit QEMU tracker reuses the CoreS3 sensors, and
the nRF52840 Renode wearable tests reuse the nRF5340 product's supported chip
declarations. The native and WebAssembly tracker SIM profiles reuse the same
CoreS3 devices. Native SIM uses shared board defaults with explicit modeled
resources. Native firmware still owns driver and HAL behavior. Use
capability mocks only for tests that exercise higher-level contracts.

Build both instruction-level and NuttX SIM images with `cargo nxrs build` and
an explicit test profile or overlay. The simulator runner consumes that build's
artifacts and connects the modeled devices. Runners that own the build recipe
accept `--build-dir` so developers and CI use the same entry point. Reuse an
existing image when multiple scenarios need the same firmware. Keep scenario inputs and result checks beside the fixture and share them across
runtimes that exercise the same behavior. Keep machine definitions, runner
transport and model corrections in test tooling.

The [device emulation guide](../website/guide/emulation.md) illustrates these
choices and their test coverage. The browser Motion Tracker demonstrates the
combined approach: single-core NuttX SIM with recorded sensor HAL sessions and
modeled native display, touch and BLE devices.

Home Cam's [recorded-video PIL test](../tests/nuttx-std/camera-pil/README.md)
injects an immutable raw camera source through the camera borrowing contract so
the target performs the product's JPEG encoding, detection and network work with
no replay copy or worker.

Replay uses one capture timeline, including gaps and sample order. A closed-loop
simulation advances its model from the firmware's accepted output. Record
simulation time and wall time separately when testing deadlines. A fixture can
embed finite data in flash or stream it over a test transport. Its storage and
transport stay with the fixture, and the tested device interface owns bounded
delivery, cancellation and final status. Reuse the existing build receipts and
test runners for input identity, output checks and resource measurements.
Report the replaced boundary and exact profile so device emulation and real
sensor, bus and actuator measurements are distinguishable.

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

app/event-demo opens IMU and GNSS streams and connects them to FusionService without naming any sensor implementation.

app/dual-imu-demo is a separate ordinary firmware image that reuses the same
IMU HAL and navigation service, creating two independent IMU/fusion pipelines. The two
acquisition sessions are independent; app instances do not require a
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

`app/microduck` keeps its synchronous robot contract beside the only consuming
controller. `RobotIo` supplies a complete body/joint observation and accepts joint
targets, and desired motion enters as a separate application command. The
qualification executable supplies a mock implementation of `RobotIo` and owns
the USB protocol. The same `control_tick` accepts physical devices through that
contract. Host MuJoCo advances physics one 20 ms interval per accepted reply. The
[qualification guide](../tests/microduck-pil/README.md) covers transport, timing,
and the limits of lockstep simulation.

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

The IMU and GNSS HALs supply ordered acquisition, latest-value publication and optional stream control. Call `imu::stream::start_published(device, publisher, sink)` or its GNSS counterpart to connect a selected device to bounded consumers. The returned handle retains the active session through cancellation and join. Navigation owns estimation and navigation telemetry.

### Service boundaries and footprint

Start with the owner and its callers. Keep adjacent behavior in modules within
that owner. Extract a crate when the contract has an independent lifecycle,
protocol, or set of consumers. Device readiness, buffering and stop belong
with acquisition. Reusable policy with independent inputs and outputs belongs
in a service. Product-only behavior belongs in the app, and ordinary I/O uses
Rust `std` directly.

Keep a service's lifecycle, policy and versioned protocol together when they
describe the same capability. Reuse domain types with identical semantics.
Expose a protocol module independently when a peer only needs to encode or
validate messages. The media-stream service's wire module defines the multipart A/V
contract, so gateway ingest can read it with the camera-side server disabled.

Use standard Protocol Buffers for new schema-based binary application protocols.
The capability owns its `.proto` schema and adjacent fixed-capacity generator
configuration. Firmware uses the pinned `micropb` Rust implementation with
only the encoding or decoding operations it consumes. The host-only
[nxrs-protobuf-codegen tool](../tools/protobuf-codegen/README.md) generates Rust
messages into Cargo output using bounded containers. Keep generated firmware
source out of version control and test the wire contract against independent peers. A peer can generate bindings
with any conforming Protobuf implementation. Keep framing, message-size bounds,
version negotiation and delivery policy with the protocol owner. Reuse existing
I/O and workers. For high-rate paths, qualify the encoded size under realistic
and worst-case inputs, allocations, stack and native throughput. See the
[telemetry Protobuf export](../service/navigation/README.md#protobuf-sensor-export)
for an implemented example.

The following existing owners cover common reusable behavior. Check their contracts before introducing another service or worker.

| Owner | Responsibility |
| --- | --- |
| [Connectivity](../service/connectivity/README.md) | Managed Wi-Fi/cellular session admission, route generations and authenticated BLE streams; HALs own native link recovery. Callers retire connections when route admission changes. |
| [Telemetry](../service/telemetry/README.md) | Generic bounded publication, report cadence, partial writes and transport delivery. Composition selects sources, rates and routes. |
| [Navigation](../service/navigation/README.md) | Ordered fusion, capture and navigation message schemas. Uses generic telemetry and connectivity. Required sensors are injected by the app. |
| [Health](../service/health/README.md) | Wearable activity, pulse and temperature processing, freshness and coordinated source retirement. |
| [UI](../service/ui/README.md) | Synchronous rendering, text, gestures and bounded chart mechanics. The application supplies page layout and actions. |
| [Map](../shared/map/README.md) | Tile protocol, viewport calculation and bounded cache. Network and display policy belong to callers. |
| [Enrollment](../shared/enrollment/src/lib.rs) and [firmware update](../shared/firmware-update/src/lib.rs) | Shared commissioning and bounded transport protocols. Admissions, deployment policy and trial health belong to the application and its peer. |

<span id="sensor-and-diagnostic-telemetry"></span>

Producers publish capability-owned typed log records through an injected telemetry sink. The existing communications owner combines the admitted records and native RAM syslog fragments on a bounded stream, with explicit framing, rates, overload and partial-write behavior. Keep persistent storage I/O off acquisition threads. The [logging and telemetry guide](../website/guide/logging-telemetry.md) shows the complete composition, and the [Motion Tracker runtime](../app/motion-tracker/README.md#system-logs-through-telemetry) specifies its product budgets and log policy.

For Motion Tracker, remote map, UTC and satellite-aiding request policy belongs to the app's communications owner. Receiver parsing, validity and delivery belong to the GNSS HAL and chip driver. The same acquisition owner continues navigation during aiding. See the [runtime assistance contract](../app/motion-tracker/README.md#live-and-predicted-satellite-assistance).

Keep OS adapters in their owning capability HAL, and keep adapters used only
for qualification under `tests/`. Reserve the root `platform/` tree for
profiles, BSP inputs and the `platform/device/` catalogue. The
architecture audit rejects dependencies from platform packages and the device
catalogue to services, including optional and target-specific edges. Service diagnostics use the existing `probe` feature when the normal
product path has no diagnostic consumer.

Applications choose any compile-time logging ceiling; shared libraries must not
set a global level through Cargo features. A runtime filter bounds output, not
linked formatting code. Keep operational faults and useful state transitions,
omit routine success dumps, and place measurement-only collection and output
behind the owning package's `probe` feature. Review newly reachable formatters
and constants when adding formatted logs to firmware.

Use the fewest threads needed to meet blocking, timing and isolation requirements.
Reuse existing execution owners when they can meet those requirements. A worker
needs an independent progress requirement, such as a blocking device or network
wait that would stall another owner. Fix blocking, contention and overload in the
work or handoff that causes them. Ad hoc priority changes to compensate for those
problems are prohibited. Set priorities only as part of an explicit scheduling
policy and qualify it under load on the target.

New workers, queues, retained frames, stack reservations and allocations need
a concrete execution or ownership reason and a bounded budget. Compare
linked sections and the unpadded image on the same target, profile and
toolchain. Account for runtime heap, task stacks, and queued payloads
separately. The [ESP32-S3 QEMU workflow](../.github/workflows/nuttx-qemu.yml)
checks linked flash, the unpadded image and static RAM on its existing tracker
builds. See [memory and image size](rust-std-footprint.md) for the accounting
and the difference between linked and measured runtime memory.

### Time synchronization ownership

Use `std::time::Instant` for deadlines and elapsed time, `std::time::SystemTime`
for wall-clock reads, and std wait facilities. [`os::clock`](../os/docs/clock.md)
owns system wall-clock writes and gradual correction. [`hal/rtc`](../hal/rtc/src/lib.rs)
owns direct access to the hardware clock. A product that sets the clock must
coordinate these writes with any other clock writer.

Motion Tracker owns UTC source admission and correction policy in its existing
event loop. The [clock qualification fixture](../tests/nuttx-std/time-sync/README.md)
drives the same controller with synthetic UTC observations.

The GNSS HAL delivers receiver UTC independently of position. Navigation
preserves the original receipt instant for consumers. Admission to clock
synchronization requires separately qualified UTC provenance and correlation
with the measurement epoch. [GNSS receiver time](../hal/gnss/README.md#receiver-time)
describes the report.

### Camera inference

`hal/detector` owns the portable detector API, models and platform-specific
execution. `service/person-detection` consumes that one HAL. Its `Session` owns bounded
inference scheduling, alert policy, event history and metadata publication.
Home-cam supplies captured JPEGs and forwards the metadata through the stream
service. The gateway uses the person-detection service's optional `wire` module with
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
sample interval and an initializer for execution constraints. The selected detector
model supplies its measured stack requirement.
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
[detection qualification](../service/person-detection/README.md) for exact bounds,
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
default `channels` feature provides a positive-capacity FIFO using Rust
`std` mutexes and condition variables. The payload storage and synchronization
objects are prepared before the endpoints are published.

- Clone `Sender<E>` for multiple producers sharing one fixed capacity.
- Give the unique `Inbox<E>` to the execution owner. It has one wait point,
  `wait(Option<Duration>)`, for events, disconnection and deadlines.
- Use `try_send` when a producer cannot wait for capacity. The short queue
  transaction holds a qualified mutex. No handler, destructor or wake callback
  executes under that lock.
- Use retained state and a wake for startup acknowledgements and coalescible
  state changes. Keep ordered measurements and operation results in bounded
  storage.

Every service keeps its event enum private and exposes narrow typed endpoints
or domain methods. The bounded inbox avoids instantiating list and rendezvous
channel implementations for each message type while ordinary Rust std channels
remain available.

The independent `latest` feature supplies fixed-reader publication when
consumers may skip intermediate values. `latest::channel::<T, READERS>` creates
one publisher and all readers during setup; non-cloneable endpoints require
mutable access and copied payloads. It adds no thread or wake mechanism.
The IMU and GNSS HALs use it for Motion Tracker's two telemetry readers,
with source-specific freshness and terminal fault policy above the generic storage.
See [observations and capture](concurrency-event-communication.md#motion-tracker-observations-and-capture)
for allocation, lifecycle, target progress and ordered-history boundaries.

For example, Fusion has one private event type:

<figure class="architecture-art">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="assets/nxrs-event-communication-dark.svg">
    <img src="assets/nxrs-event-communication.svg" alt="IMU, GNSS and lifecycle inputs share one 64-slot fusion inbox. One fusion worker waits for input or a freshness deadline, updates its private estimators and returns to the same wait." loading="lazy">
  </picture>
  <figcaption>The navigation demo uses the default 64-slot fusion inbox. One worker owns the estimators and expires stale results even when sensors stop sending data. <a href="assets/nxrs-event-communication.svg">Open SVG</a>.</figcaption>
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
The IMU and GNSS HALs publish readings and invoke bounded sinks on their
acquisition tasks. Fusion uses a timed wait when input freshness or a
retained solution must expire. Hardware readiness and
acquisition deadlines belong to the HAL providers.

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
IMU samples can be rejected and counted when Fusion is saturated; that loss also
invalidates the affected estimator's history. Shutdown or configuration control
generally requires a reliable path. Reliability does not mean introducing an
unbounded queue.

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
| `app/motion-tracker` | `imu` | `nxrs-imu` | Private provider selected by the profile |
| `app/home-cam` | `camera` | `nxrs-camera` | Private provider selected by the profile |
| `app/home-cam` | `settings` | `nxrs-settings` | Credential custody for versioned Wi-Fi and enrollment records; provider protection is explicit |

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

Use Rust std for time reads and waits. [`os::clock`](../os/docs/clock.md) supplies
system wall-clock mutation. Sensor timestamp domains remain explicit device contracts.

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

`platform/` groups profiles by OS and, for NuttX, by MCU family and board. It
also contains the device catalogue.

- Host platform profiles live under `platform/<os>/`.
- NuttX board profiles and BSP resource mappings live under
  `platform/nuttx/<mcu-family>/<board>/`. Shared chip inputs live at the MCU
  family level. The native simulator has its mapping in `platform/nuttx/sim/`.
- `platform/device/` contains the `nxrs-device` crate, which supplies portable
  named devices and concrete resource construction.
- host orchestration and Cargo adapters live under `tools/`;
- platform code does not construct services or run the application through a
  second launcher.

Changes to dependency sources live separately in `upstream/`, grouped by
dependency with their patches, revision pins and provenance. `external/`
remains the pinned upstream source; builds apply patches to archived copies.
See [upstream patchsets](upstream-patchsets.md) for the active series and
optional proposals.

The Cargo firmware frontend combines these inputs through
`cargo nxrs build <app-target>`:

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
| device catalogue crate | HALs, drivers and shared libraries |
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

The [event-driven navigation demo](event-driven-demo.md) composes the portable IMU, GNSS and navigation interfaces. The host and QEMU mock-device runs establish lifecycle and delivery behavior with controlled inputs. Use the device-specific qualification for physical sensor behavior.

## IMU/GNSS estimation

Navigation owns sensor fusion, capture and published estimates. Each IMU has an independent estimator and input history; one worker processes the configured estimators. A sequence gap or inbox overflow resets the affected estimator. The worker publishes complete estimates and makes stale or failed output unavailable. Raw sensor delivery remains independent.

Use device-clock acquisition timestamps and actual 3D GNSS position, NED velocity and positive accuracy estimates. Late or invalid fixes are rejected explicitly. The selector retains a healthy source and switches when its solution is unavailable; it does not average correlated solutions. The numerical path, input requirements, budgets and tests are documented in [navigation](../service/navigation/README.md) and [Motion Tracker](../app/motion-tracker/README.md#vehicle-navigation). Qualify the full selected estimator count on the target.

[Original measurements and test details](https://github.com/yongkyuns/nxrs/blob/27043c54e2ef9cc38ffc76109df01768967257d8/docs/architecture.md#imugnss-estimation).

## Multi-app and multi-instance proof

The [event-demo](../app/event-demo/) and [dual-IMU demo](../app/dual-imu-demo/) are independent consumers of the same capability interfaces. Named device accessors refer to canonical devices; opening the same device twice returns Busy. Separate devices can acquire independently. Mock profiles are explicit fixtures. An unbound required capability must fail admission. See [the composition contract](static-device-composition.md).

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
