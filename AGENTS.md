# Plain language

Use plain English in replies, documentation, issue and PR text, UI labels, and
new names. Prefer familiar words that say what something does. Use "where each
setting comes from" or "setting source" instead of "provenance", "resource
breakdown" or "record" instead of "ledger", and "test" instead of "witness" when
describing a test. Apply the same judgment to similar wording.

Keep necessary technical terms precise and explain them when the reader needs
help. Preserve exact existing filenames, commands, API names and machine-readable
fields when referring to them; do not rename interfaces solely to simplify prose.

# Embedded execution requirements

NXRS runs on embedded devices. Reliable and predictable behavior, high
performance, and low latency are non-negotiable. Implementation convenience
must not weaken these requirements. Read
[Embedded execution requirements](docs/architecture.md#embedded-execution-requirements)
before designing or reviewing runtime changes.

Qualify the affected call path through initialization, first use, normal work,
overload, faults, recovery and teardown. Account for heap activity, stack,
blocking and native dependencies. Keep fault construction and retention typed;
do not add avoidable formatting or boxing allocations to failure handling.
Ordinary logging is not a panic, OOM or ISR reporting mechanism. Record explicit
budgets, failure behavior, evidence and remaining qualification in the owning
document; keep host, target-build and physical measurements distinct.

For device emulation tests, keep production execution on the target and replace
the lowest device boundary needed for the test. Use a test profile, overlay or
fixture and keep its transport out of application logic. Record which paths run
and which devices are emulated. Follow [the firmware test pattern](docs/architecture.md#test-firmware-with-emulated-devices).

For production telemetry logging, use the selected native RAM syslog path and
the existing communications owner. Do not reintroduce a synchronous console
sink or a second retained log queue. Keep byte-stream loss and framing explicit;
see [Motion Tracker system logs](app/motion-tracker/README.md#system-logs-through-telemetry).

Define explicit Rust worker stack reservations in the owning component, using
`std::thread::Builder::stack_size` or the existing shared acquisition helper.
Use common measured defaults for embedded workers
across supported targets. Keep distinct requirements for models, native ABIs
or genuinely different execution paths with the owning component. Avoid
profile fields and generated factory arguments for ordinary worker stacks.
The native application entry task can still use firmware entry metadata.
Check peak stack usage with the existing resource qualification and retain
the measured headroom for the affected paths.

# Service ownership and footprint

For service changes, read [Service boundaries and footprint](docs/architecture.md#service-boundaries-and-footprint)
and use the `nxrs-service-boundaries` skill in `.agents/skills/`.
Identify the existing owner and production callers before adding a crate. Keep
reusable capability policy, lifecycle and state together behind a small typed API.
Keep device-specific waits, retries and shutdown with the HAL. Extract a service
for an independent, reusable contract. Apps construct and connect capabilities,
coordinate startup and shutdown, and own product-specific workflows and policy.

- Use the fewest threads that satisfy blocking, timing and isolation needs.
  Prefer synchronous helpers and existing workers. Give each active owner one
  logical wait point. Justify a new thread and its stack with an independent
  progress requirement. Set priorities only as part of a target-qualified
  scheduling policy. Fix contention and blocking at their source.
- Connect producers directly to consumers through narrow, typed, bounded
  event endpoints injected at composition time. Keep routine data, state changes
  and requests off the app's event loop unless the app owns the interaction.
  Define overload and retain terminal state even if notification fails.
- Use shared memory sparingly when large payloads make event transfer costly.
  Bound the storage, define write ownership and reader lifetime, and use a
  qualified synchronization primitive. Publish before notifying. Keep rendering
  and I/O outside shared locks and bound contention on time-sensitive paths.

For new schema-based binary protocols, use capability-owned Protobuf schemas
with bounded `micropb` firmware codecs and the `nxrs-protobuf-codegen` host tool.
Generate firmware bindings into Cargo output; keep the schema and its bounds
with the capability. Reuse generic telemetry for bounded stream delivery without
requiring unrelated sensor or application protocols.
Publish typed Protobuf log records through an injected telemetry sink. Let
composition select retention, rates and routes, and use the existing
communications owner to multiplex native syslog and Protobuf records into one
bounded stream when supported by the peer. Producers own schemas and values;
transport, encoding admission and storage policy stay with their respective
owners. Keep length limits, version negotiation and transport ownership explicit.
See [Service boundaries and footprint](docs/architecture.md#service-boundaries-and-footprint).

Keep fixture-only helpers under `tests/`, and keep service policy and runtime
adapters out of the root `platform/` tree. Reuse the portable operation, inbox,
and owner where their contracts match. Budget new workers, queues, retained
buffers, allocations, dependencies, and linked bytes against the existing
product path.

# HAL architecture rules

Read `docs/hal-platform-architecture.md` and `docs/nuttx-device-access.md` before
changing a HAL, its platform wiring, or a native bridge. These are implementation
requirements, not aspirational guidance.

For declarative builds and static device ownership, also read
`docs/peripheral-composition.md` (construction, lifetime and qualification). It defines the target for issue #246:
shared host preparation, additive driver features and canonical static physical
instances. Existing local emitters, global sensor guards and audit expectations
are migration baselines, not requirements to reproduce them. Replace affected
checks with the new invariants in the implementation PR while preserving
portability, dependency, native-boundary and lifecycle coverage. The OS/provider
`selected` module convention below is separate from additive chip modules.

- Keep host build tooling and Cargo adapter source under `tools/`. Firmware
  manifests may reference adapters through declared build dependencies.
  Platform directories hold declarative profiles and BSP inputs. The
  `platform/device/` crate owns concrete device construction. Drivers and HALs
  retain their runtime and native ABI sources.
- For peripheral composition work, also read `docs/peripheral-composition.md`. Composition version 1, ordered
  overlays, resolved-profile build wiring, and the migrated IMU/GNSS bindings
  are implemented. Use the profile resolver and normal build/inspection entry
  points. Keep retired sensor selectors and their translation paths out of new wiring.
- Keep managed capability APIs and acquisition implementations in their HALs.
  HALs are capability/subsystem boundaries, not vendor register HALs. Reuse Rust
  `std` directly; do not add a mandatory driver layer for ordinary OS operations.
  Capability-specific native adapters stay with their owning HAL. Threads,
  queues and executors require an execution need, not merely another component.
  Reusable chip protocols belong in `driver/<device>` with sensor-specific APIs
  over existing Rust bus traits. Shared synchronous device contracts belong in
  `driver/peripheral`; chip drivers implement them directly. The IMU contract
  owns device configuration, physical measurements and device errors; its HAL
  adds stream metadata, resource ownership and delivery/lifecycle policy.
  Drivers must not depend on capability HALs, applications or services. Use `hal/<capability>/src/platform/` for OS
  implementations; the root
  `platform/` tree owns product profiles and BSP inputs. The `platform/device/` crate
  owns concrete device composition.
  Profile bindings name actual operating systems: `linux`, `macos`, `windows`,
  or `nuttx`. The coordinated host `simulation` binding is available to IMU
  and GNSS only through a distinct simulation profile. `mock` is an explicit
  test fixture. Rust `std` is an available
  environment, never a platform, provider choice, profile, or Cargo feature.
  Use Rust std for ordinary OS operations. Independent timer notifications
  belong to the timer HAL; messaging carries timer events like other events.
  New OS-specific capability implementations belong at the owning HAL/driver
  boundary. System clock control and calling-thread execution support belong in `hal/time`
  and `hal/execution`, with independent profile bindings. Mounted filesystem
  capacity belongs in `hal/storage`; it uses the compiled target OS because a
  standard filesystem path identifies the volume. Native system logging belongs
  in `hal/syslog`; the logging service exposes system-log access. TLS
  and SSH remain shared protocol libraries. Media recording uses ordinary Rust files in
  `service/media-recording`, independent of a hardware binding.
  Shared Rust behavior belongs in ordinary modules outside `src/platform/`;
  OS-specific code stays under its actual OS directory. Do not copy std code
  into OS folders or reintroduce `std`/`native` pseudo-platforms.

- Reusable hardware resource access belongs in `driver/<resource>`. `driver/i2c`
  and `driver/gpio` support NuttX only and own their descriptors and embedded-hal
  implementations. GPIO owns registration/rollback and reports teardown failures
  through a task-context hook; the consuming HAL retains quarantine policy.
  `shared/acquisition` supplies task lifetimes, cancellation and one NuttX
  poll/pipe binding for IMU, GNSS and audio. It has no profile binding. The
  owning HAL defines event admission, overload, terminal delivery and cleanup.
  Applications use the owning capability API. `imu::Session` and `gnss::Session`
  describe acquisition lifetimes; synchronous chip operations remain driver
  contracts.
  `hal/settings` is settings storage for small persistent application records.
  Applications own their record formats; build settings live in product profiles.
  Catalogues supply concrete resource configuration; sensor HALs own acquisition policy; chip drivers
  consume bus traits without depending on the concrete adapter. Do not add speculative OS
  backends, host stubs or another logical profile alias. Host tests inject
  test-only bus bindings. IMU and GNSS drivers own their `bindings.toml` declarations;
  the composition crate in `platform/device/` or a product-owned catalogue imports them
  through normal Cargo path dependencies, including workspace inheritance.
  Product workspace metadata may select that catalogue without an SDK registry edit.
  Sensor HALs must not depend on concrete sensors or composition.
  An optional NuttX dependency registers a driver and supplies its
  Cargo feature. Shared tooling generates the driver's typed construction from
  its binding and the selected resource. Catalogue-owned `resource-features`
  maps bus kinds to ordinary declared features; select only the resources of
  consumed capabilities through Cargo's resolved graph. Keep common instance,
  alias and endpoint-claim validation independent of capability acquisition policy.
  NuttX profile builds use
  `cargo nxrs build`. Internal Cargo adapters and editor checks consume its
  validated receipt and prepared native resources. Portable library tests and
  explicit host fixtures may use Cargo directly. Product
  profiles select BSP resources, native pin settings and peripheral addresses. The BSP mapping
  derives NuttX Kconfig and endpoint paths together; reject conflicting overrides
  and unsupported registrations. Shared tooling emits fixed
  typed resource bindings and checked-in factory selections. Acquisition consumes
  constructed devices through the shared contract, without chip constructor traits.
  Do not restore per-field Rust schemas or model-enum mappings.

- Keep the profile's authored fields in `tools/build-support/schema/fields.json`.
  HAL manifests, driver binding declarations and BSP resource mappings supply
  the available implementation and hardware choices. Regenerate the editor
  schemas and website reference with `cargo nxrs profile generate` after changing
  these inputs. The build resolver remains responsible for merged configuration,
  resource claims and native Kconfig validation. Do not maintain separate lists
  of settings for editor completion, discovery or documentation.
- Product profiles are the single source for device/resource composition and
  supported pin selections. Reuse native NuttX Kconfig, board headers and
  initialization for MCU pins and electrical behavior. Resource `kconfig` tables
  name the binding's admitted native pin symbols; mappings identify their native
  numbering namespace and fixed reservations for conflict checks. Do not maintain
  a second GPIO/pinctrl catalogue or infer native port/mux encoding. NuttX checks
  ranges/dependencies; verify its effective configuration against requested values.
  Checked BSP mappings in each NuttX board directory under `resources/<native-board-id>.toml`
  derive NuttX configuration and Rust endpoints together. NuttX owns actual MCU
  initialization and registration; declarations cannot invent missing BSP support. A resolved hardware profile must select concrete
  supported devices; simulation uses a separate explicit profile and coordinated
  session. Use mock bindings in explicit test and qualification profiles.
  Physical IMU and GNSS aliases select supported hardware bindings.
  Generate only validated constants and checked-in factory selections. Cargo
  dependencies must be declared before build scripts run. Keep runtime policy
  out of build support and preserve detached-consumer qualification.

- Each capability owns its Rust API and errors. Share a contract only when the
  consumers intentionally implement the same protocol. Similar enum variants
  alone are not a shared contract.
- Rust owns HAL behavior: validation, state machines, resource ownership, queues,
  synchronization, retries, cancellation, recovery, deadlines, and error policy.
- Use qualified `std::fs`, `std::io`, `std::net`, `std::thread`, and `std::sync`
  directly where they express the operation. Do not add a C/POSIX wrapper layer
  or duplicate an ordinary Rust implementation for each platform. IP data
  transport uses one shared Rust socket implementation. Wi-Fi/BLE
  control still needs native radio APIs. Share identical Rust protocol/resource
  helpers (such as Linux GIO); keep radio schemas and device policy local.
  For each NuttX endpoint, prefer qualified std operations first: UART data uses
  `File` and `Read`/`Write`; termios, readiness and device controls may need thin
  native bindings. Use embedded-hal adapters for transaction/pin semantics std
  cannot express, and chip/protocol drivers where Nxrs owns that behavior.
  Profiles borrow declarative bindings, overlays and aliases from Zephyr; NuttX
  retains MCU wiring and VFS registration. Resource/device/alias records describe
  composition, not mandatory runtime layers or a replacement for std handles.
- Private C/Objective-C is allowed only for target-header ABI translation and
  native SDK operations that Rust/std cannot directly express. Keep bindings
  mechanical. A scalar ABI does not make a C state machine a thin binding.
- Calls between Rust modules use typed Rust functions or private traits. Do not
  export a C HAL API, opaque context pointers, numeric status protocols or raw
  command/event layouts merely to connect Rust providers to Rust callers.
  C exports needed only by SDK tests belong under `tests/`, enabled only
  for those tests. Actual SDK callbacks still use the required native ABI.
- Keep private ABI glue beside its owning Rust provider in that provider's
  `ffi/` directory, including the Rust foreign declarations. Shared SDK bindings
  keep those declarations beside their shared native adapter. Do not create a
  parallel `hal/<capability>/ffi/<platform>`
  tree or impose one C HAL API across platforms. Each provider consumes only
  the SDK/target operations it needs; shared behavior and contracts stay in Rust.
- An OS provider uses APIs common to its supported targets. Keep hardware-specific
  APIs, headers, and target-identity conditions out of shared implementations.
  Use profiles and BSP composition for board peripherals, wiring, and bring-up.
  Use reusable drivers for peripheral protocols. Scope any remaining private
  HAL adapter to the hardware its ABI depends on, whether that is a peripheral,
  chip, or board. Bind it at build or factory time below the portable HAL API.
- Avoid redundant `nxrs_` prefixes on private functions, native ABI symbols,
  internal cfg names and files. Retain namespacing only where an external
  interface or global symbol collision makes it necessary.
- App and service source, manifests and build scripts must contain no OS/board
  cfg, native imports, device paths or platform inspection. Apps may use the portable `device` capability modules to select named devices.
  Services receive normalized HAL references from callers. Other app/service platform dependencies remain forbidden. Only catalogue
  wiring and qualification may use `imu::construction`; apps/services cannot create
  a second instance for an endpoint. Catalogues contain no acquisition/runtime policy.
  Platform and device catalogue code stay application-agnostic. Build frontends
  accept the selected entry
  as input and never name an app or add an app-specific runtime crate.

- Platform/provider selection belongs in crate/module wiring and platform-local
  factories. Shared APIs, controllers, workers, and I/O algorithms must not use
  platform/provider flags or inspect platform identity. Supply explicit resource
  configuration and provider-reported capabilities instead. Use Rust's
  `target_os` only at OS module/factory boundaries; profiles enable capabilities
  and select explicit simulation or qualification fixtures. Profile-selected HALs use one
  internal `platform` value at their module boundary. It names the exact
  validated binding (`nuttx`, `linux`, `macos`, `windows`, `mock` or `simulation`),
  with no selector for unbound capabilities; do not collapse OS names to `hardware`.
- Cargo manifests declare component dependencies. The product profile selects
  hardware, providers and hardware-dependent build inputs. Use one app entry
  path and handle unsupported hardware and initialization failures through
  portable capability results. Declare `required-capabilities` only when a
  product needs build-time rejection of profiles lacking a binding.
  Use short Cargo package and Rust crate names for SDK components. Declare
  workspace members once and use ordinary `cargo add <package>` to generate
  local path dependencies. Keep established externally visible identifiers stable.
  Keep Cargo features to a minimum. Reserve additive features for independent
  software functionality, formats, algorithms, driver implementations and
  diagnostics at the owning module boundary. Product-controlled implementation
  features are derived from the profile. Do not add app features for selecting
  hardware or product build dependencies. Do not maintain a global feature-name
  allowlist. Keep optional instrumentation under `probe`. The detector
  product/model rules below still apply.
- Use one `cfg_if::cfg_if!` block for provider selection in each HAL or profile-selected shared native library's
  `src/platform/mod.rs`. Declare named provider modules and alias the active
  module as `selected`. Keep local providers, including mock and simulation,
  under `src/platform/<binding>/mod.rs` and the unavailable fallback in
  `src/platform/unbound.rs`.
  BLE and Wi-Fi keep every `platform` condition in that selector, including the
  admission of shared Rust support modules. `shared/radio-types` is dependency-free
  and used directly only by BLE and Wi-Fi.
  Keep constructors and unavailable stubs in those implementations. Keep host tests
  that inject provider source in separate test wiring. Prefer fixed named exports.
  The selector must not contain implementation bodies or force its entire public namespace
  into the crate root. A crate's public API should be explicit in `lib.rs`;
  private placeholder/backend types need not become public to support `open()`.
  Gate a coherent module once instead of repeating its condition on each type,
  implementation and constructor. All HAL selectors must name their exports;
  wildcard re-exports in selectors or crate roots are forbidden by the audit.
  Use `std::net` directly for TCP and UDP. Keep packet adapters used only by
  qualification in its fixtures. Storage recording is `media_recording::recording`
  through the additive, nondefault `recording` Cargo feature, independent of
  hardware admission. The synchronous `recording::record_file` operation takes an exclusively
  created empty `std::fs::File`.
  Shared file replay is explicit functionality, not a platform backend:
  `camera` exposes it through its additive `replay` Cargo feature, with no
  default and no hardware-profile requirement. Native qualification enables it
  directly; shared test support and core-only fixtures do not enable software I/O.
  Do not reintroduce OS whitelists or unavailable replay stubs. See
  `hal/camera/README.md` for the public API and compatibility aliases.
  Keep model features in the detector HAL; services consume `detector::Detector`
  directly, without model feature forwarding or compatibility facades.
  Qualification controls belong in fixtures and named experiment cases, not
  production platform APIs. Use one `probe` feature for optional diagnostics
  and the tests that need them. Select coherent tracing implementations at a
  module boundary; keep cfg conditions out of acquisition logic and individual
  tracing fields/methods.
  Ordinary tests and executables need no diagnostic feature.
  Product profiles select a detector model and sampling interval; the detector owns
  its model-specific stack requirement. Build frontends
  derive its internal dependency features automatically when the product consumes
  detection. Do not add manual model switches, a second model-selection
  environment variable, or model features to app/service manifests. Explicit
  model features are for HAL qualification only. Model dependencies remain
  explicit in the detector HAL; benchmark choices use typed cases, never boolean
  cfg aliases or a feature for each measurement axis.
- Deadline-sensitive paths on fixed-priority targets reserve workspace during
  setup and reuse it through the owning component's normal API. Qualify shared
  heap access across Rust and native calls. See
  `docs/concurrency-event-communication.md`.
- Never busy-wait for hardware timing intervals, work, resource availability
  or another context to advance. Block on readiness or a deadline, or return a
  typed nonblocking result to the owner. Qualify progress and retry bounds for
  supported targets.
- Hardware acquisition is event-driven. GNSS UART reads and IMU FIFO
  draining belong to HAL providers, never service polling timers. Services receive
  normalized typed messages through bounded channels. ISRs and interrupt-context callbacks only
  perform qualified bounded notification; never call service handlers, allocate,
  wait for queue capacity, or invoke std/Crossbeam channels from ISR context.
  Defer parsing and I/O to task context. Declare overload/loss policy, retain
  terminal faults independently of delivery, wake waits on cancellation, and
  explicitly join acquisition before releasing resources. An unwired sensor may
  explicitly use an ODR-derived HAL timer feeding the same FIFO path; a timer is
  only a wake hint, never proof of data readiness. A configured IRQ failure must
  fail rather than silently switching modes. See
  `docs/concurrency-event-communication.md`.
- Keep native callback registration, execution-context constraints, and lifetime
  barriers explicit. Moving behavior to Rust must preserve quiescence before
  freeing callback context, DMA buffers, descriptors, or interface leases.
- Core-only legacy fixtures belong under `tests/`, including compatibility
  wrappers. They do not justify C/POSIX implementations in production HALs.
- Keep `hal/ffi-boundaries.toml` limited to actual native ABI glue. No radio
  migration exceptions remain. Do not introduce C orchestration or relabel it
  as ABI glue to make an audit pass. Private D-Bus schemas and SDK callback
  state belong to each owning Rust HAL; native objects stay opaque.

Run `python3 tools/check-architecture.py`, its host regression tests, and the
relevant HAL/provider qualification tests. Preserve overload, rollback, sticky
failure, shutdown, and callback-lifetime tests when moving implementation. A
host build is not evidence of NuttX ABI or physical hardware qualification.

The detector capability owns its common Rust API, model preprocessing and
native compute adapters. Its OS implementations live under
`hal/detector/src/platform/`. The root `platform/` tree supplies build/product wiring only. Shared models and
SDK compute adapters remain ordinary modules in that HAL. Gate optional models
at their module boundary with Cargo features; do not create generated model cfg
aliases or gate individual implementation items. Model compilation is independent
of profile admission; the platform factory owns acquisition. A Rust detection
service owns scheduling, temporal confirmation and alert policy. Keep camera
acquisition independent of model execution: transfer bounded owned copies,
discard excess work, and join workers before releasing their storage. Product
wiring supplies execution budgets; shared inference and alert policy must not
inspect platform identity. Expired/failed inference means unavailable, never
clear. Record the source, version and preparation of models and weights. Keep
independent engine, dataset and device measurements reproducible; video FPS and
inference FPS are separate metrics.
On fixed-priority targets, nonblocking handoff must also avoid spinning behind
a preempted lower-priority producer. Use bounded try-lock transfers or a
qualified protocol; a channel method named `try_recv` alone is not that proof.

Keep detector compute contexts scoped to synchronous native numerical execution.
The Rust provider owns serialization and restoration of prior native state;
preprocessing, postprocessing and idle time must not leave a newly enabled
accelerator context behind. Qualify CPU/execution constraints explicitly.

For detector performance qualification, compare the exact pinned model's vendor
benchmark with measured pipeline stages, and distinguish CPU time from wall time
under load. Report achieved observation cadence separately from the requested
sampling budget and video FPS. Keep memory/cache/clock choices in product wiring
and qualify their resource costs and physical throughput; throttling alone does
not establish an efficient detector implementation.

Detection delivery is a versioned application protocol above the HAL. Keep its
bounded Rust wire contract shared by camera publication and gateway validation;
do not serialize SDK objects or expose native detector details. Media progress
and detection progress have independent freshness deadlines. Slow subscribers
must not block capture or accumulate inference work. Clients expire stale or
failed detection as unavailable, including across backgrounding and source
replacement. Live boxes require a qualified source-frame-to-rendered-frame
mapping; arrival order and similar clocks alone are not synchronization.
Carry source identity through encoded access units and match the actual decoded
image before rendering annotations. Reject missing, ambiguous or stale mappings;
bound retained image buffers and clear overlays without further network input.
For localized detectors, confirmed presence follows accepted objects. Rejected
raw peaks must not indefinitely preserve a positive state after boxes disappear.

# Native camera clients

Read `docs/client-camera-architecture.md` before changing client session ownership,
playback admission, native decoding/rendering or capture. Keep UI and native
resource lifetimes in each client; share the gateway schemas and one behavioral
fixture corpus. A camera owns its peer, detection namespace, retry and capture
jobs. Retiring resources and replaced enrollments still occupy decoder slots
until callbacks, renderers, WHEP cleanup and capture finalization have joined.
Full screen reuses its camera session; offscreen renderers release their surfaces.
Do not trade exact decoded-image identity for timestamp or arrival-order guesses.
Android MediaCodec input tokens and byte-buffer output require the independent
alternating-pixel test before changes; the SDK texture path is not qualified.
Run the shared core/native suites and `clients/tests/multicamera_reference.py` with
the relevant native runner. Report actual rendered FPS separately from codec and
source FPS, and label emulator/simulator results separately from physical devices.

# Repository skills

Use the matching repository skill for substantial work; load only the workflow
needed for the task. These skills supplement this operating contract and the
existing architecture documents.

| Task | Skill |
| --- | --- |
| Design or review service ownership and firmware footprint | [nxrs-service-boundaries](.agents/skills/nxrs-service-boundaries/SKILL.md) |
| Reproduce a bug or performance regression | [nxrs-debug](.agents/skills/nxrs-debug/SKILL.md) |
| Review a change against its requirements and repository rules | [nxrs-change-review](.agents/skills/nxrs-change-review/SKILL.md) |
| Compare interfaces or record a consequential design decision | [nxrs-design](.agents/skills/nxrs-design/SKILL.md) |
| Improve the development workflow after an observed problem | [nxrs-retro](.agents/skills/nxrs-retro/SKILL.md) |
| Write or audit READMEs, API docs, guides, diagrams, or the documentation website | [nxrs-documentation](.agents/skills/nxrs-documentation/SKILL.md) |

Keep durable project facts in their existing source documents and link to them
from skills. Choose routine implementation details within the authorized scope;
ask when an unresolved requirement or consequential tradeoff needs the user's
decision. See [skill attribution](.agents/skills/ATTRIBUTION.md) for upstream sources.
