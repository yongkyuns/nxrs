# HAL and platform architecture

A reusable application should be able to request a capability without knowing which OS function or chip supplies it. A HAL owns that capability’s Rust contract, including the resource lifetime. Each capability lives in one crate. Applications use library names such as `wifi`, `ble`, `imu`, and `camera`. Cargo uses the same short package names for in-tree capability crates.

Start with [Drivers and HALs](../website/guide/hardware.md) if you are choosing an interface for an application. This reference defines the ownership and implementation rules for contributors.

## Capability boundaries and execution

`hal/` owns capability/subsystem APIs and their implementations, rather than
vendor register HALs. Consumers use portable contracts; private implementations
may use their native OS or SDK. Native code does not all belong in `driver/`.

| Responsibility | Owner |
| --- | --- |
| Ordinary files, sockets, threads, synchronization, time reads and waits | Rust `std`, used directly |
| System wall-clock mutation using qualified libc bindings | [`time`](../hal/time/README.md) |
| Native system diagnostics and bounded log acquisition | [`hal/syslog`](../hal/syslog/README.md) |
| Calling-thread scheduling, memory placement and resource observations | [`hal/execution`](../hal/execution/README.md) |
| Mounted filesystem space | [`hal/storage`](../hal/storage/README.md) |
| Authenticated transport and maintenance access | `shared/tls`, `shared/ssh` |
| Bounded media recording and file publication | [`service/media-recording`](../service/media-recording/README.md) |
| Direct retained hardware-clock access | `hal/rtc` |
| Reusable chip protocols and hardware-resource adapters | `driver/<device-or-resource>` |
| Managed capability behavior and private OS/SDK adapters | Owning `hal/<capability>` |
| Task lifetimes, cancellation and native readiness | `shared/acquisition`, an internal dependency of the acquiring HALs |
| Small persistent settings records | `hal/settings` supplies storage; the application owns the record formats |
| Device selection, resource bindings and execution budgets | Product profiles and build wiring |

Use a capability-specific contract with explicit supported configuration,
buffer ownership, completion, cancellation and failure semantics. Normalization
does not imply equal hardware capabilities or a universal device API.
`peripheral::imu::Imu` supplies synchronous device operations; `imu::Session`
and `gnss::Session` describe active acquisition lifetimes.

A HAL may run an event loop when required for readiness, blocking device I/O
or quiescent shutdown. The same HAL owns its validation and retry policy. A
driver may need execution when the hardware requires it. Current IMU chip
contracts create no threads. Each `Worker::start` in `shared/acquisition` starts one
Rust thread. IMU and GNSS count lost measurements under backpressure and retain
a terminal failure independently in the joined result. Audio owns a single
latest-block slot and reports terminal faults through the stream. The shared
worker receives a task body and caller state; the HAL defines what it delivers
and when it releases the resource.

The implemented [peripheral composition design](peripheral-composition.md)
defines reusable sensor-specific drivers, embedded-hal resource adapters and
validated device/alias bindings in profiles. The
[qualification checklist](peripheral-composition.md#composition-qualification) records the required tests.
Composition version 1 and ordered overlays
resolve the supported hardware bindings for physical IMU and GNSS aliases. Named
test and qualification profiles can select explicit mock bindings.

## Declarative builds and static devices

The [static-device contract](peripheral-composition.md#static-device-composition) defines one permanent object per
configured physical endpoint. Aliases share its ownership; separate endpoints, including two of
the same model, can acquire independently. Named access creates a reference; `open` creates a
session. Retirement retains ownership through final delivery, callback and descriptor cleanup.
See [supported capability
coverage](peripheral-composition.md#static-device-composition-current-coverage-and-remaining-native-endpoints).

[Peripheral composition](peripheral-composition.md) defines driver-owned bindings, BSP resource
mappings and profile validation. Build preparation activates only consumed drivers and native
helpers through ordinary Cargo edges. Drivers consume existing Rust resource traits; HALs add
acquisition, metadata and lifecycle. Concrete construction lives in the device catalogue. No
runtime catalogue or heap boxing is required.

## Required implementation boundaries

The capability API and implementation are Rust. Rust owns validation, resource
ownership, queues, synchronization, state transitions, retries, cancellation,
recovery, deadlines, and error policy. Each capability owns its errors; shared
delivery contracts do not imply a shared device-error enum. Generic channels and
owned delivery results live in `shared/messaging`, below HAL and services. A
producer accepts a typed callback; it never depends on a service inbox type.

`settings::Store` is the settings storage API. Home-cam uses it for Wi-Fi settings
and gateway enrollment. NuttX provides named records through `/dev/config`;
the Rust provider owns the descriptor and validates keys and buffer lengths.
The application controls record encoding and when to read or commit a record.
Product profiles bind this capability with `settings = "nuttx"` in `[hal]`.
Use `std::fs` for ordinary files and product profiles for build configuration.

Mounted filesystem capacity is a native OS operation on a standard filesystem
path. `hal/storage` selects this intrinsic implementation at its OS module
boundary without a device or profile binding.

Use ordinary qualified `std::fs`, `std::io`, `std::net`, `std::thread`, and
`std::sync` operations directly wherever available. One standard-library
implementation can serve several platforms. Do not wrap normal POSIX file,
socket, or thread operations in a second C adapter.

Private C/Objective-C is restricted to mechanical target-header ABI translation
and native SDK calls that Rust/std cannot directly express. Constructing a
device-specific ioctl argument or registering a native callback can require
such glue. Workflow sequencing, event queues, retry loops, connection recovery,
and storage rollback belong in Rust. A fixed-width scalar C API is not by itself
evidence of a thin binding.

Rust modules call one another through typed Rust functions or private traits.
Do not route Rust-to-Rust calls through C exports, opaque context pointers,
numeric status protocols or raw command/event layouts. Native error values are
translated at the SDK boundary. C-facing adapters used only by SDK witnesses
live under `tests/host/radio_shims`, enabled only in those test builds; they do
not determine the production provider interface. Actual native callbacks keep
the ABI and lifetime rules required by their SDK.

<figure class="architecture-art">
  <img src="assets/nxrs-interface-boundaries.svg" alt="Portable application code uses capability APIs or Rust std. Each capability selects a private Rust provider that uses the required standard-library, driver or native support." loading="lazy">
  <figcaption>The embedded NuttX path illustrates the boundary. Other OS providers follow the same separation between shared Rust behavior and native implementation. <a href="assets/nxrs-interface-boundaries.svg">Open SVG</a>.</figcaption>
</figure>

Platform/provider flags are allowed at build selection and module/factory
wiring boundaries. Shared APIs, controllers, workers, and I/O algorithms must
not branch on `target_os`, `platform`, or platform environment
variables. Rust model features select model code, never an OS.
Each HAL's `src/platform/mod.rs` uses one `cfg_if::cfg_if!` block to alias a named
provider as `selected`. Re-export specific items and keep constructors in the
providers. Local providers, including mock and simulation, use
`src/platform/<binding>/mod.rs`; the unavailable fallback uses
`src/platform/unbound.rs`. A branch can select a shared crate module directly
when platforms use the same implementation.
Identical Rust implementations remain ordinary shared modules outside
`platform/`; selecting acquisition does not duplicate them per OS. Wi-Fi and
BLE selectors also admit their shared support modules, keeping all binding
conditions out of their crate roots and implementations. Native source
injection for host unit tests belongs in separate test wiring. Test private
behavior through its owning modules where possible, replacing native operations
at that boundary rather than recompiling the API and acquisition sources.
Cross-crate resource witnesses may retain explicit source injection under tests.
HAL selectors name their exports explicitly.

Shared OS implementations use APIs available across their supported targets.
Choose the scope of a hardware dependency from the interface it needs.

- Board profiles and BSPs own which peripherals are present, their pins and buses,
  and how they are brought up and registered. CoreS3 selects a BMI270 IMU while
  the WROOM camera profile selects an OV3660. Both use an ESP32-S3. The selected
  devices reach applications through their existing portable capability APIs.
- Reusable peripheral protocols belong in `driver/<device>`. A board profile
  and the device catalogue bind those drivers to concrete resources.
  For cameras with separate sensor control and image acquisition, the profile's
  `camera.sensor` selects a compatible Rust sensor binding. The BSP separately
  selects the native capture controller and its pins. A common NuttX sensor
  adapter registers the sensor with V4L2, and the camera HAL opens its video
  endpoint. Existing native camera drivers use that same endpoint contract.
  The sensor control contract advertises its qualified fixed output mode;
  drivers and capture controllers must support the selected electrical interface.

- When a capability needs a hardware-specific ABI, isolate the calls in a
  private adapter scoped to that peripheral, chip, or board. Bind the adapter
  at build or factory time.

NuttX native preparation selects one private variant alongside the common ABI
sources. A matching `ffi/boards/<board>/` implementation takes precedence over
`ffi/chips/<chip>/`. The names come from the effective NuttX headers using
`CONFIG_ARCH_BOARD`, `CONFIG_ARCH_BOARD_CUSTOM_NAME` for custom boards, and
`CONFIG_ARCH_CHIP`. If a HAL defines variants and none match, its chip directory
can supply `unbound`, or its board directory can supply `unbound` when there
are only board variants. The build rejects a missing implementation.

The architecture audit checks shared providers for hardware-specific API calls,
private hardware headers, and target-identity conditions.

Platform factories supply hardware resource configuration. Worker owners define
stack reservations in Rust code. Providers report capabilities, which shared
behavior consumes directly.
Ordinary `cfg(test)` and language/ABI requirements inside a platform provider
remain appropriate.
The exact `#[cfg(not(target_os = "none"))]` gate may omit a std-only public
handle from legacy core-only contract fixtures. It does not select a provider;
shared runtime behavior still contains no OS selection.

Native callback and DMA ownership still require explicit lifetime proofs. A
refactor must preserve cancellation, quiescence barriers, bounded overload,
sticky failures, and release ordering. Retain tests of those guarantees when
moving behavior across an FFI boundary.

Legacy core-only fixture implementations belong under `tests/`, not in
production HALs. Radio behavior now lives in the owning Rust providers, including
NetworkManager/BlueZ schemas, station setup, discovery, bounded queues and
retirement. `hal/ffi-boundaries.toml` inventories only remaining ABI glue; no
radio migration exceptions remain. The architecture audit checks that inventory
and rejects platform selection in shared Rust modules.
Inventory checks support review; they cannot prove that C code is mechanical.

## Strict portability above the HAL

Applications own their ordinary `main()` and workflows. App and service source,
manifests and build scripts contain no OS/board cfgs, native imports, device
paths or platform inspection. Apps may select named devices through portable
capability modules in `device`; services receive HAL references.
All other app/service dependencies on platform code remain forbidden. Catalogue
construction depends on HAL runtime and concrete drivers, never the reverse.
HAL construction modules are reserved for catalogue wiring and qualification.
Repository architecture checks and the product build's selected-consumer source
check reject direct app/service use, including external consumers. Public safe
constructors remain available to trusted catalogue factories; these checks do not
reserve resources against handwritten duplicate factories or native opens. See
the [ownership boundary](peripheral-composition.md#static-device-composition-permanent-device-objects-and-temporary-sessions).
Unbound HAL factories keep
the same API and return `Unsupported`; applications never select a provider to
compile. The architecture audit rejects these violations without app exceptions.

Platform code owns target configuration, driver registration and generic build/
entry wiring. It receives an application descriptor as input and contains no
application identities, runtime crates or command-specific branches. Profiles
supply resource configuration; capability HALs consume the applicable data.
Console byte-stream ownership belongs to the console HAL; calling-thread
scheduling controls belong to `execution`. Standard Rust still owns files,
sockets, thread creation, waiting and joins. Device-specific qualification stays
under `tests/`.

`console::open_binary(timeout)` acquires the configured console with raw byte
handling and finite per-read/write waits. It owns an independent nonblocking
descriptor and restores the previous terminal settings before releasing its
lease. The caller still bounds complete frames and sessions, runs as the
foreground console command, and uses a profile that keeps other writers off
the stream. The provider uses native readiness with ordinary `File` I/O and
adds no worker. A profile must reserve receive space for the largest peer burst;
a stream interface alone does not guarantee lossless native buffering.

`hal/syslog` owns the native diagnostic sink and one nonblocking log reader.
The NuttX provider uses ordinary Rust file ownership with its build-validated
device name. The Linux provider reads the system journal through a host-only
follower and a nonblocking pipe. Formatting
and diagnostic wire encoding stay in `service/logging`; navigation-specific encoding stays in `service/navigation`;
drain cadence and destination selection belong to the product's existing
communications owner. This boundary supplies neither a second log store nor a
panic/OOM/ISR reporting API.

## One platform selection

Choose the application and complete product profile. NuttX builds use the validated frontend:

~~~sh
cargo nxrs build event_demo-pico2_mock
~~~

Host fixtures may select `NXRS_PLATFORM=mock`, `linux` or another supported profile for one
Cargo invocation. Without a profile, portable contracts compile with no implicit provider. The
`simulation` binding is explicit for coordinated IMU/GNSS. `std` is the shared environment, not
a selectable binding. Independent replay and recording features remain available without
hardware admission. See [build selection](build-system.md) and
[profiles](../website/guide/profiles.md).

## Source organization

| Path | Responsibility |
| --- | --- |
| `hal/<capability>/src/lib.rs`, `api.rs` | Public capability and explicit exports |
| `hal/<capability>/src/platform/mod.rs` | One provider selector with named exports |
| `hal/<capability>/src/platform/<binding>/` | Private implementation, minimal ABI glue in `ffi/` |
| Ordinary modules outside `src/platform/` | Shared Rust behavior, controllers, models and software functionality |
| `driver/<resource>` and `driver/<device>` | Reusable resource access and chip protocols |
| `shared/acquisition` | Worker lifetime, readiness and cancellation |
| `platform/device/` | Typed construction from validated bindings |
| `tools/build-support`, `tools/detector-build-support` | Host preparation and Cargo adapters |

Use one OS implementation for APIs available across its supported targets. Keep shared Rust
behavior outside OS directories. Choose hardware-dependent private ABI variants at the boundary
and keep Rust declarations beside native source. Reuse a common native protocol helper only when
the contracts match (such as `driver/linux/gio` for Linux Wi-Fi and BLE).

Drivers implement their own chip APIs and shared synchronous device contracts directly. The HAL
owns lifecycle and stream metadata without introducing another chip constructor abstraction.
App/services operate through portable contracts. See [peripheral
construction](peripheral-composition.md#static-device-composition) and [NuttX ABI rules](nuttx-device-access.md).

The crate root denies unsafe code; reviewed native adapters contain the required unsafe
operations. Keep production code separate from qualification source injection. Portable host
checks do not establish native ABI or hardware behavior.

| Compile-time control | Owner and purpose |
| --- | --- |
| `platform` | Private HAL selector; actual validated binding or unbound fallback |
| `target_os` | OS module/factory boundary |
| Optional Cargo features | Independent software operations, algorithms, models and additive drivers |
| `probe` | Optional diagnostics; select the coherent tracing implementation once |

Model-specific features belong to the detector HAL and are derived from the product profile.
Explicit diagnostic features are selected through normal Cargo edges. Keep probe and provider
conditions out of shared runtime algorithms. Use `cfg(test)` and named fixture targets for
tests. Benchmark choices use validated typed cases, with instrumentation separated from primary
measurements. Avoid redundant `nxrs_` prefixes on private names.

Use the [camera API guide](../hal/camera/README.md) for optional replay and named/default
access. Use [build-system](build-system.md) for package-specific generated inputs and native
helper admission.

[Original detailed reference](https://github.com/yongkyuns/nxrs/blob/6b34010a7b47cf36c29c7fc016ed3c23c1396f87/docs/hal-platform-architecture.md#source-organization).

## Platform variants and validation

Platform defaults live in the leaf platform directory
(`platform/<os>/` for hosts, `platform/nuttx/<mcu-family>/<board>/` for NuttX). Test profiles live in
`tests/profiles`. Names are unique across both locations. A product variant may
extend an actual OS or board profile and override
selected `[hal]` bindings. `simulation` runs coordinated IMU and GNSS.
`host-imu` exercises scripted IMU acquisition with GNSS unbound. Core-only
contract checks use the unbound Cargo configuration.

An optional NuttX profile `cpus = 1` or `2` derives the SMP enablement, CPU count
and checked requirements; it does not introduce CPU identity into shared code.
An optional detector `compute-core` pins its numerical lease. The factory
validates actual CPU capabilities before acquisition; shared model code has no
core or platform knowledge.

Bindings merge by capability; a TOML overlay may add a capability the base
leaves unbound, while `"none"` explicitly removes an inherited binding in a
named child. Other fields and tables replace the parent's value except for
explicitly documented merge rules. `[kconfig.values]`
merges by native symbol, with `"default"` releasing an inherited entry. Git
records platform history; named variants represent actual board/product/test
differences.

The resolver rejects unknown/ambiguous platforms, inheritance cycles,
unknown implementations and target/OS mismatches. The firmware preflight also
checks an application's declared `required-capabilities`. A missing required
binding fails before dependency setup. An optional unbound capability must
not silently turn into a mock.

Cargo tracks the platform environment, inherited profile files and resolver
as build inputs. Switching platform in an existing target directory therefore
reruns selection. Normal third-party dependencies still use Cargo manifests;
conditional Rust modules do not replace Cargo dependency management.

At the current baseline, each consumed HAL owns its native C helper compilation
through its package-local build script. A profile binding alone cannot cause an unconsumed HAL's sources
to compile. For NuttX, the controller prepares the headers and captures Make's
actual compiler/ABI flags before Cargo runs; the owning HAL builds a private
archive with that context. Additive functionality features can gate their own
helpers. Additional qualification C sources remain explicit integration inputs.
Helpers compile with the configured target headers, never as host objects.
Dependency changes remain traceable patches under `upstream/`.

## Ownership and shared behavior

A HAL manages its resource and lifecycle. Independent execution needs a reason; ordinary
synchronous work uses the caller’s context. Reuse the existing owner for readiness, cancellation
and recovery. `wifi::Controller` and the portable BLE GATT client own typed operation identity
and deadlines. The connectivity service adds product-neutral route/session policy.

Wi-Fi and BLE scan workers isolate blocking native I/O. Stop admission, retire callbacks and
join before releasing the resource. Failed cleanup retains the first terminal fault and native
lease until successful retirement. Persistent failure requires recovery or reset; Drop requests
cleanup without claiming completion.

On NuttX, stopping a Wi-Fi provider releases its IP lease and may leave the station
associated. If a profile grants exclusive station use, the next explicit Connect can
retire that retained association before applying credentials and obtaining a fresh lease.
A shared station or an owner with an active lease still requires explicit disassociation.

BLE discovery is bounded and best-effort. Peer identifiers expire with the scanning session and
discovered attributes with the connection generation. The GATT client integrates bounded
requests and replies into the caller’s event loop using `poll` and the next deadline. Drain
updates before waiting. Cancel or timeout closes admission until both link and callbacks retire.
Remote ATT rejection can leave a valid connection usable.

| Provider | Native execution and scope |
| --- | --- |
| NuttX | Existing LPWORK for GATT, flat build with one LPWORK consumer; one active client; values up to 64 bytes and complete reads only |
| macOS | Serial CoreBluetooth queue; nonblocking submit/poll and explicit callback retirement |
| Linux | Private GIO executor; bounded D-Bus replies and callback lifetime; requires exclusive control of the selected peripheral |

Private SDK callbacks own stable storage until detached. A full event queue must not prevent
owner cleanup. Providers retain the underlying runtime’s actual errors and capabilities. Use
[BLE qualification](../tests/nuttx-std/ble/README.md) and [Wi-Fi
qualification](../tests/nuttx-std/wifi/README.md) for exact native behavior.

`wifi::open_for_quiescence()` exclusively controls the interface after ordinary sessions join.
Quiesce explicitly before flash work, verify down state, then resume before reopen. An uncertain
transition quarantines admission until reset. The [firmware update guide](firmware-updates.md)
covers the complete workflow.

[Original detailed reference](https://github.com/yongkyuns/nxrs/blob/6b34010a7b47cf36c29c7fc016ed3c23c1396f87/docs/hal-platform-architecture.md#ownership-and-shared-behavior).

## Current radio qualification

Wi-Fi and BLE own their native radio lifecycle, callback barriers and error reporting. Check the [Wi-Fi HAL](../hal/wifi/src/lib.rs), [BLE HAL](../hal/ble/src/lib.rs), [Wi-Fi fixture](../tests/nuttx-std/wifi/README.md) and [BLE fixture](../tests/nuttx-std/ble/README.md) for supported modes and exact qualification. Linux private D-Bus tests exercise IPC behavior without RF; macOS radio qualification is limited to recorded physical cases. Require evidence of native cleanup before releasing an interface lease. macOS saved Wi-Fi credentials require explicit `CredentialStorage::SystemManaged` opt-in; Linux activation uses volatile client-bound profiles.

[Original measurements and test details](https://github.com/yongkyuns/nxrs/blob/27043c54e2ef9cc38ffc76109df01768967257d8/docs/hal-platform-architecture.md#current-radio-qualification).

## Regression checks

~~~sh
python3 tools/check-architecture.py
python3 -m unittest discover -s tests/host -p test_deployment.py
python3 -m unittest discover -s tests/host -p test_hal_boundaries.py
python3 -m unittest discover -s tests/host -p test_camera_organization.py
python3 tools/check-hal-isolation.py --out target/hal-isolation-new
cargo test --locked -p camera --features replay
cargo test --locked -p wifi -p ble --lib --tests
~~~

The isolation check records clean Cargo artifacts and actual emitted provider
cfgs, compiles portable core/WASM variants, runs independently checked native
examples, and rejects unsupported platform/target combinations.

## Detector ownership and portability

The detection service owns scheduling, alert policy, event history and bounded,
versioned metadata publication. It consumes only `hal/detector`. Home-cam
supplies captured JPEGs and hands the service's encoded metadata to the stream
service. The gateway builds the detection service's `wire` module with inference
disabled and validates and authenticates metadata independently of video encoding. SDK/model details stay below
the detector API. Subscribers use latest-value delivery and independent source
and inference expiry; slow readers cannot block capture. iOS expires status
using monotonic receipt deadlines. Live boxes require a qualified mapping from
source frame identity to the displayed video frame. The annotated ingest path
carries identity in each H.264 access unit; the native decoder joins its RTP
timestamp to the actual decoded image buffer before the renderer consumes it.
Retained buffers and pending identities are bounded. Missing, aliased or expired
identities suppress boxes, and local timers clear overlays when input stops.
Localized presence policy uses accepted boxes; rejected raw model peaks cannot
indefinitely retain `Person`. Presence-only providers retain score hysteresis.
See
[camera detection delivery](camera-detection-delivery.md) for the schema,
resource bounds, authentication and synchronization limits.

`hal/detector` owns the `Detector` contract, capability-owned errors, borrowed
`Image` input, reported `Capabilities`, normalized bounded person boxes and model
implementations. `detector::open(Config)` acquires the profile-selected detector;
applications do not import an SDK or select a backend. OS factories reuse the shared Rust model implementation; the NuttX factory
adds its compute-context lease around the same preprocessing, numerical
kernels and postprocessing. Model compilation is
optional. Gate each optional model at its module boundary with its Cargo
feature; do not generate a second model cfg or scatter model guards through
its implementation. Compile requested SDK/model code independently of profile
admission. Acquisition remains platform-factory wiring and returns `Unsupported`
when unbound. Requesting unavailable localization also returns `Unsupported`.

`service/person-detection` owns its bounded worker, frame-copy admission, timeouts,
failure/expiry state and temporal alert policy. It consumes the detector's common
API. The camera HAL and capture loop do not know which detector executes the
work. Platform identities and SDK layouts never enter those shared algorithms.

PICO uses only the pinned ESP-DL numerical operators. Rust validates/decompresses
JPEGs, decodes model confidence/boxes, bounds candidate/output storage and applies
NMS. A fixed, hash-verified graph is configured at build time; no model loader,
FreeRTOS task launcher, camera SDK, flash/partition reader or native alert logic
is linked. Private SDK allocator/timing hooks and object ownership stay beside
the consuming provider's FFI. The owning Rust worker joins before its numerical
engine is dropped; the SDK launches no asynchronous work or callbacks.


A detector's native compute context is a Rust-owned scoped resource. Activate it
only around synchronous native numerical execution, serialize owners when the
native context requires it, and restore prior state before releasing the lease.
Do not leave a globally enabled accelerator context as a side effect of a frame
call. Unsupported CPU/execution configurations must fail qualification rather
than inheriting an unproven context-lifetime assumption.

Detector performance qualification compares the exact pinned model's vendor
benchmark with measured pipeline stages. State differences in input encoding,
tensor-copy scope, CPU time and wall time before comparing latencies. A requested
sampling interval is a product budget; report achieved observations/s and decoded
video FPS independently. Memory/cache/clock settings belong to product wiring,
with explicit resource costs and physical qualification. Duty cycling protects
capture but does not by itself demonstrate efficient model execution.

## Consistent profile consumption

Use the same validated `NXRS_RESOLVED_PROFILE` receipt across adapters. Conflicting profile
name, target or stale inputs fail. NuttX builds require prepared resource archives. Explicit
host fixtures and portable contracts may use Cargo directly.

[Static
composition](peripheral-composition.md#static-device-composition-implementation-availability-and-static-selection) and
the [build reference](build-system.md#cargo-component-selection) define additive chip/resource
features, detached product catalogues and consumed helper selection.

Profile endpoint settings such as `[camera].device`, `[display].device`, `[watchdog].device`,
`[rtc].device`, `[flash].device` and `[wifi].interface` select actual BSP registrations. Build
validation emits private constants; endpoint settings do not create native drivers. Changing
away from a native provider drops its inherited endpoint configuration.
