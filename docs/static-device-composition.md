# Declarative builds and static device instances

**Status: accepted November 8, 2026; named IMU, GNSS, battery, LED, display, touch, audio and camera access implemented.**
[Issue #246](https://github.com/yongkyuns/nxrs/issues/246) tracks implementation.
This decision extends the [peripheral composition architecture](peripheral-composition.md)
and supersedes its HAL-local emission and singleton IMU construction approach.
The [follow-up implementation sequence](peripheral-composition-plan.md#static-device-follow-up)
defines the migration and evidence gates. Existing qualification results continue
to apply only to the revisions and configurations they measured.

A product can refer to one sensor by more than one logical name. Both names
need to reach the same configured device so they share its acquisition state.
This design explains how the build creates those physical instances and how
an application obtains one through a portable device interface. The
[profiles guide](../website/guide/profiles.md#device-instances) introduces the
application-facing distinction.

## Decision

HAL packages own runtime contracts and acquisition. The platform composition crate owns
concrete sensor construction and imports driver-owned supported binding declarations.
Native LED, display, touch, audio and camera access refer to their HALs' existing static objects so default opens and
generated aliases share ownership. The shared build system resolves profiles and generates
validated configuration and instance declarations. Cargo features enable the
required implementations. Every configured physical device in the firmware's
active instance set has one shared, statically allocated, opaque object with
its own configuration, persistent instance storage and the ownership/fault state
required by its capability. Aliases refer to those objects.

Applications keep using capability contracts and logical aliases. Fixed hardware
is bound to concrete implementations at build time. Multiple devices, including
multiple devices using the same implementation, are supported by construction.

## Terms

| Term | Meaning | Example |
| --- | --- | --- |
| Capability | A portable API with observations, requirements, errors and lifecycle semantics | IMU measurements and acquisition |
| Implementation | Runtime code that implements the capability using a chip driver or OS facility | IMU acquisition using the BMI270 driver’s shared device contract |
| Resource | An OS/controller facility needed by an implementation | I2C controller, UART, GPIO interrupt or SPI chip select |
| Device instance | One configured physical endpoint whose identity and state are shared by its aliases | BMI270 at address 0x68 on the sensor bus |
| Alias | A logical name that refers to a device for a product purpose | Default IMU, front IMU or backup IMU |
| Acquisition session | A temporary, exclusive owner of active use of a device | A running sample worker with stop/join operations |

An alias refers to the existing allocation. Two aliases can refer to one device,
sharing that device's ownership policy. Two identical chips
at different endpoints are two devices using one implementation.

Resource bindings describe construction inputs and may resolve directly to Rust
std handles. Apply the [std-first interface choices](peripheral-composition.md#use-existing-rust-resource-interfaces)
when extending composition. Permanent device identity preserves peripheral
ownership; ordinary files and socket connections need no generated device object.
Preserve exclusive ownership where required even when the underlying handle is a
`File`. Profiles select supported BSP resources and native pin settings once;
build support derives NuttX configuration and Rust endpoint paths together.
NuttX owns MCU pin encoding, electrical setup, initialization and registration.
Nxrs checks declared pin claims in the BSP's native numbering namespace and
verifies effective NuttX configuration. Bindings, overlays and
aliases select their use without imposing an additional runtime access layer.

The firmware's active instance set consists of configured physical devices for
capabilities both admitted by the profile and consumed in the target production
Cargo graph. Available devices in a full board profile must not add an unconsumed
HAL, driver, helper or static allocation to an application. Validate required
aliases against the active set. Profile resolution validates physical records
against the declared capability catalogues, including records for an explicit
`none` provider; inspecting these declarations does not activate their packages
in Cargo. Generation and native preparation use the consumed target graph. This rule
does not introduce a new profile field or a runtime device registry.

## Implemented shared sensor preparation

IMU and GNSS use one generator in shared build support. The composition crate
imports version 2 binding declarations from each capability's chip drivers. Build support selects
bindings by compatible and bus, then emits typed resource bindings, one
instance per selected device, and alias accessors. Build support instantiates the types exported by the selected drivers. This follows
[Zephyr's devicetree instantiation pattern](https://docs.zephyrproject.org/latest/build/dts/howtos.html#write-device-drivers-using-devicetree-apis).
Package discovery, receipts and Cargo rebuild tracking include the exact catalog
bytes. The reusable I²C resource adapter now lives in `driver/i2c`; IMU owns only its
stream metadata, acquisition and optional transaction timing.

One shared Cargo adapter admits each consumed physical capability. The
composition crate uses additive capability features to keep their dependencies
independent. The build derives chip features before compilation and generates
one canonical instance per physical record with named alias accessors. GNSS preserves
receiver/serial rollback and per-instance quarantine through sink retirement.

### Implemented IMU device access

`device::imu::<device_name>()` returns the configured device directly.
`aliases.imu` selects `device::imu::primary_imu()`; `imu_<alias>` adds another accessor in
`device::imu`. All return `&'static impl imu::Device` for the same canonical
object. A single IMU needs no alias; multiple IMUs require an explicit default.
Accessor name collisions between different devices are rejected. `Device::open`
accepts configuration and a typed sink; `open_default` uses the driver's default.
The result is an exclusive `Session`, separate from permanent identity. Consumers acquire through these device methods. The explicit mock fixture has primary and
secondary devices. The SDK catalogue’s `secondary()` accessor reports `Unsupported`
when a profile supplies no secondary IMU, including coordinated simulation.
Portable services
can receive the selected reference through `ImuService::start_on(device)`.

Each NuttX instance owns resource-opening and initialization callbacks and a
`Mutex<Option<device::Device<S>>>`, plus a private `DeviceState` recording
`Available`, `InUse` or `Faulted`.
The driver initializes at acquisition and remains in that static slot while
active. Retirement destroys the sink, cleans up/drops the driver and resource
handles, then drops its `DeviceUseGuard` to make the device available again.
Cancellation setup or thread-start failure also retires the slot. Failed cleanup
keeps that device faulted until restart.
Two aliases remain Busy through terminal delivery; independent devices can run
concurrently with different settings. No runtime device registry is introduced.

Host witnesses cover same-model/mixed pairs, aliases, independent faults,
backpressure, dropped sessions and IRQ cleanup isolation. Same-output Cargo
rebuilds exercise single/multiple instances and all four supported sensor/bus
bindings. Target compile/link evidence is separate from physical qualification.

### Current coverage and remaining native endpoints

Generated device names currently cover IMU, GNSS, battery, LED, display, touch, audio and camera. IMU
and GNSS hold exclusive sessions. Battery guards each synchronous status request
and returns `Busy` on overlap; it has no long-lived acquisition session.
Applications use names grouped by capability. This is not yet a complete physical
hierarchy that applications can traverse. Configuration describes supported
device/resource relationships; named access does not require a runtime registry.
The existing profile and build reports expose these connections in a
[`hardware` view](../website/guide/profiles.md#inspect-a-profile-before-changing-it).
It groups declared devices by controller path and links their aliases and signals;
the checked CoreS3 display connection appears under its SPI2 controller. Native
endpoints without recorded controller connections remain separate leaves.

LED supports one configured set, identified as `led`. `device::led::led()`,
`primary_led()` and profile-defined aliases return that same permanent
`led::Device`. Its synchronous `open()` shares ownership with `led::open()` and
native `UserLeds::open()`. The existing `[led].device` setting supplies the path,
defaulting to `/dev/userleds`; no bus or chip declaration is needed. Composition
v1 validates the derived endpoint and aliases through the shared generator.
Unversioned profiles retain the default accessors. The device remains in the HAL
to preserve those existing open APIs without a dependency cycle or a second
ownership flag. The acquired handle gains no fields, worker or queue.

Display supports one configured panel, identified as `display`.
`device::display::display()`, `primary_display()` and profile-defined aliases
return the same permanent `display::Device`. Its `open()` shares ownership with
`display::open()`. A NuttX profile must supply `[display].device`, the current
provider's dedicated SPI bus endpoint. Aliases name that one panel; the
configuration does not add another panel or share its bus with another resource.
The existing display handle is returned directly, preserving its synchronous
`draw_strip()` implementation. Named access adds no handle fields, worker,
queue or ownership flag. Composition v1 validates the endpoint and aliases;
profiles without that header retain the fixed default accessors.

The CoreS3 BSP mapping also describes the existing native display registration.
The hardware report places its matching endpoint under `/dev/spi2`, including
the native Kconfig settings and fixed GPIO reservations. SPI pin choices and
the I2C0 pins used during display initialization come from the existing profile
settings. GPIO35 is the BSP's command/data output; GPIO4 keeps the SD slot
deselected. These are checked descriptions of native behavior, not another
product pin configuration. The normal pin checks now reject a UART or other
resource that conflicts with these pins; the sensor bus can still share I2C0
using the same native settings.

Claims follow `ESP32S3_M5_CORES3_LCD`, because native board initialization runs
independently of the Rust display provider. Changing `hal.display` or its path
does not release pins while that registration remains enabled. An unmatched
display path remains a separate report entry. Both enabled and disabled
registration settings are checked against later native overrides and effective
Kconfig; change the owning profile setting before resolving the hardware.
Native-only profiles load the mapping without enabling unrelated board options.
Configuration inspection identifies profile sources for variable pins and the
BSP mapping for fixed requirements.

This extension changes host validation and reports only. It adds no firmware
objects, accessors or runtime lookup. The
[board-source test](../tests/host/test_cores3_native_mapping.py) checks actual
registration and GPIO calls against the mapping, including changed-source
negative controls. It does not qualify native ABI or physical operation.
Touch's I2C address and the LCD's AXP2101/AW9523 power/reset relationships remain
outside the connection report; no additional owners are created for those chips.

Touch supports one configured touchscreen, identified as `touch`.
`device::touch::touch()`, `primary_touch()` and profile-defined aliases return
the same permanent `touch::Device`. Its `open(sink)` and `touch::open(sink)`
share the existing owner and worker. A NuttX profile must supply `[touch].device`;
the shared resolver normalizes that path and rejects conflicting endpoint claims.
Aliases refer to the whole touchscreen and require composition v1; unversioned
profiles retain the default accessors. Obtaining a device reference does no I/O.
Acquisition stays `Busy` through failed-setup cleanup and through sink and
descriptor destruction after cancellation or sink completion. Dropping the
session requests cancellation; `join()` waits for retirement and permits a new
open even while the joined session value remains alive. The static object
contains the existing atomic flag; the session handle and event path gain no
fields, allocations, workers or queues. Host lifetime tests and the native
tracker-device fixture cover these guarantees. Firmware size and physical touch
timing remain target qualification, separate from source inspection.

Audio supports one configured capture endpoint, identified as `audio`.
`device::audio::audio()`, `primary_audio()` and profile-defined aliases refer to
the same permanent `audio::Device`. Its `open()` and `stream(stack_bytes)` use
the existing admission shared with `audio::open()` and `audio::stream()`. Stream
acquisition occurs in the worker; admission errors remain stream results.
Failed stop or Drop retains native buffers and admission for a later open to
retry. Named access adds no handle fields, allocation, queue or worker. The
existing `[audio].device` and `slot` settings select the endpoint and input slot;
composition v1 adds aliases and profiles without that header keep default names.
See the [audio contract](../hal/audio/README.md) for cleanup and test boundaries.

Camera supports one configured endpoint, identified as `camera`.
`device::camera::camera()`, `primary_camera()` and profile-defined aliases
return the same permanent `camera::Device`. Its `open()` shares ownership with
`camera::open()` and returns the existing camera implementation directly. A
NuttX profile supplies `[camera].device`; the shared generator validates its
endpoint and aliases. Unversioned profiles retain the default accessors.
`stop()` retains ownership for another start on the same handle. Drop releases
ownership after safe cleanup; failed DMA shutdown keeps ownership and buffers
reserved until reboot. The native handle gains no fields, worker, queue or
ownership flag. Configured mock access shares this open/drop rule, while
explicit scripted fixtures and replay remain independent.

[Issue #246](https://github.com/yongkyuns/nxrs/issues/246) tracks the remaining
hardware hierarchy and qualification work. These native capabilities reuse
their existing `[capability].device` settings, share identity across named and
default access, and omit unconsumed capabilities. Target size, physical timing
and whole-product resource measurements remain separate from the naming API.

## Current implementation and migration boundary

The baseline inspected for this decision is
[`15f547594512528db7cae43a7bd1293ee54668e3`](https://github.com/yongkyuns/nxrs/commit/15f547594512528db7cae43a7bd1293ee54668e3).
Recheck the implementation branch before changing it.

| Area | Baseline | Accepted target |
| --- | --- | --- |
| HAL host work | Local `build.rs`, IMU `build/emit.rs`, GNSS inline emission | Declarative HAL metadata processed by shared build tooling |
| Resolver | Capability/model-specific projections and sibling binding-file inclusions | Package-discovered schemas and generic validated rendering |
| IMU dependencies | Both sensor drivers are unconditional NuttX dependencies | Ordinary optional dependencies selected for required implementations |
| IMU construction | One generated `MODEL`, `BINDING` and `STACK_BYTES`, then a model match | Concrete binding and instance declaration for each configured device |
| IMU ownership | One global `OWNED`, including IRQ failure paths | Ownership and fault state per canonical device |
| Public lifetime | `Imu` represents an active acquisition session | Permanent device identity plus the existing session lifecycle |

See the baseline [IMU build script](https://github.com/yongkyuns/nxrs/blob/15f547594512528db7cae43a7bd1293ee54668e3/hal/imu/build.rs),
[emitter](https://github.com/yongkyuns/nxrs/blob/15f547594512528db7cae43a7bd1293ee54668e3/hal/imu/build/emit.rs), [manifest](https://github.com/yongkyuns/nxrs/blob/15f547594512528db7cae43a7bd1293ee54668e3/hal/imu/Cargo.toml),
[sensor modules](https://github.com/yongkyuns/nxrs/blob/15f547594512528db7cae43a7bd1293ee54668e3/hal/imu/src/sensors/mod.rs),
[NuttX factory](https://github.com/yongkyuns/nxrs/blob/15f547594512528db7cae43a7bd1293ee54668e3/hal/imu/src/platform/nuttx/mod.rs),
[device owner](https://github.com/yongkyuns/nxrs/blob/15f547594512528db7cae43a7bd1293ee54668e3/hal/imu/src/platform/nuttx/device.rs),
[IRQ owner](https://github.com/yongkyuns/nxrs/blob/15f547594512528db7cae43a7bd1293ee54668e3/hal/imu/src/platform/nuttx/irq.rs),
[session API](https://github.com/yongkyuns/nxrs/blob/15f547594512528db7cae43a7bd1293ee54668e3/hal/imu/src/api.rs), and
[composition resolver](https://github.com/yongkyuns/nxrs/blob/15f547594512528db7cae43a7bd1293ee54668e3/platform/build-support/src/composition.rs).
At that baseline, the IMU projection selected only the default alias despite the
device map allowing multiple records. The current IMU generator and runtime
implement simultaneous named instances; the table retains the migration baseline.
A constant model match may optimize away; these source facts alone do not prove
that both drivers remain in the linked firmware.

## Source and build ownership

| Owner | Responsibilities |
| --- | --- |
| `hal/<capability>` | Managed public contract, acquisition/lifecycle policy and OS resource integration; static LED, display, touch, audio and camera objects for named and default opens |
| `platform/` composition crate | Portable named accessors, concrete sensor/resource wiring, sensor static declarations and their Cargo dependencies |
| `driver/<device>` | Reusable chip protocol, supported settings/resource bindings, chip-specific API and direct implementation of shared device contracts; no dependency on HALs, services or profile resolution |
| `driver/peripheral` | Synchronous per-peripheral contracts; no resource construction or acquisition runtime |
| Provider-local `ffi/` | Mechanical ABI source for the consuming provider |
| Product profile and overlays | Physical devices, BSP resource/pin assignments, aliases, requirements and budgets |
| BSP resource mapping | Supported registrations, native pin symbols/numbering, fixed reservations, endpoint paths and required Kconfig |
| Shared build support/controller | Schema discovery, resolution, validation, generic Rust generation, feature requests, target/native compilation and records of build inputs |
| Cargo | Software dependency and feature resolution |
| OS/BSP | Controller registration, physical wiring, kernel facilities and qualified transaction behavior |

Remove custom HAL-local host emitters, `build/` generation modules and local
`build.rs` orchestration as capabilities migrate. Runtime implementations and
native ABI source remain with their owners. Moving C/Objective-C compilation
does not move the source or device policy into `platform/`.

Extend the existing pre-Cargo `configure_profile` path in the build controller.
Do not add a second deployment graph, generated application manifest, launcher,
arbitrary build plugin system or service/capability solver.

### Declarative configuration contract

Binding catalogs describe supported device/resource combinations and one reviewed
implementation ID. The implemented resource vocabulary covers I²C endpoints with
optional GPIO readiness, SPI chip-select endpoints and UART endpoints. Rust defines the configuration and
constructor types. Shared generation produces literal resource values and
checked-in implementation selections; IDs are validated single type names,
not arbitrary Rust paths. Extending resource kinds belongs in shared tooling;
adding a sensor using an existing kind needs no generator model table.

Keep this finite construction convention as static instance generation is added.
Do not restore per-field Rust projection schemas, programmable TOML, templates or
per-HAL host callbacks. Cargo features enable implementations through declared
edges; they do not themselves name arbitrary Rust constructor paths.

The selected product workspace's `workspace.metadata.nxrs.device-catalogue`
can locate a product-owned composition crate; otherwise the SDK supplies its
default catalogue. Renamed optional NuttX path dependencies register drivers,
including dependencies inherited from the declaring Cargo workspace. The
dependency alias supplies both the Rust crate name and the Cargo feature.
The driver declares its capability and binding files. The generator qualifies
the binding's exported type with that alias and supplies the resource adapter
types. Catalogue-owned `resource-features` metadata maps resource kinds to ordinary
Cargo features. A key such as `gnss/gpio-interrupt` takes precedence over the
unqualified resource key for that capability. Required chip and resource
features are additive and are
requested only for capabilities consumed in the target graph. The
[composition README](../platform/README.md) shows registration and detached
product configuration, including the current path-source requirement.
The production dependency closure must contain its declared inputs. Shared support must not
embed another package's catalog using a hardcoded sibling `include_str!` path.
Profiles contain data and supported identifiers, never executable source paths.

### Preparation and generated-input handoff

Before compiling target crates, the common build path must:

1. Resolve the profile and ordered overlays with package-owned schemas; validate
   resources, devices, aliases and requested capability requirements.
2. Derive the union of required implementation features for consumed components
   and request them through valid declared Cargo edges. Ask Cargo for the actual
   production graph using the real compiler, target and feature settings.
3. Generate typed configuration and one declaration per active device,
   with package-specific provider selection and explicit aliases.
4. Compile the consumed packages' required native helpers against the configured
   target headers/SDK and supply the correct link inputs.
5. Compile through Cargo and record selected packages, generated-input identity
   and final image evidence.

The integration must preserve features, aliases, dependency defaults, workspace
inheritance and detached app-to-service-to-HAL consumers. A build script cannot
enable a dependency after Cargo resolution, and a controller cannot arbitrarily
toggle an unreachable transitive dependency feature. Use legitimate dependency
edges or forwarding owned below the portable application/service policy boundary;
reject unsupported compositions with actionable diagnostics. Do not silently
rewrite application manifests or recreate Cargo's resolver.

Removing HAL build scripts also removes their package-local `OUT_DIR`,
`rustc-cfg`, `rustc-env` and native link emission. The implementation must
supply a concrete replacement for all of them before deleting the old path.
An application build script cannot broadcast its outputs into dependency crates.
Provider selection must retain per-package scope: a single global
`platform` value cannot represent mixed hardware, mock and unbound HALs.

Write generated files atomically outside source directories. Key outputs by the
resolved configuration, target, package/schema inputs and generator revision;
retain semantic and source fingerprints. Preserve content-stable files, reject
stale or mismatched inputs and isolate concurrent builds. NuttX profile builds
use `cargo nxrs build`. Underlying Cargo adapters and editor checks consume its
validated receipt and prepared native resource archives; they do not resolve a
board profile from its name alone or compile resource fallbacks. Ordinary
Cargo remains available for portable contracts and explicit host fixtures. Apply
the same rules to detached consumers. No entry point may silently reuse the last
product's configuration.

Native compilation still follows the consumed Cargo graph and required features.
Record the target compiler version, flags, header sources, freshness, archive ownership and
unconsumed-helper exclusion. Central orchestration is not permission to compile
every helper mentioned by a profile.

## Implementation availability and static selection

Declare drivers as renamed optional Cargo dependencies:

~~~toml
[target.'cfg(target_os = "nuttx")'.dependencies]
bmi270 = { package = "nxrs-bmi270", path = "../driver/bmi270", optional = true }
lsm6dso = { package = "nxrs-lsm6dso", path = "../driver/lsm6dso", optional = true }
~~~

These dependencies can coexist. Each exports its own concrete type implementing
the common device contract. The generator uses the dependency alias and binding
implementation name directly; no catalogue-local chip module or model table is
needed. Gate resource adapter code at coherent module boundaries. The existing
OS/provider-level `selected` module remains a separate concern.

The optional dependency alias supplies the chip feature; catalogue-owned
`resource-features` supplies mapped resource features. Cargo resolves those
declared edges before construction is generated. Do not add a redundant binding `source` field,
a generated file-selection module or generated boolean aliases for the same
choice. Avoid feature conditions scattered through methods and algorithms.

| Configured hardware | Implementations enabled | Physical objects |
| --- | --- | --- |
| One BMI270 | BMI270 | One |
| Two BMI270s at distinct endpoints | BMI270 | Two independent objects |
| BMI270 and LSM6DSO | BMI270 and LSM6DSO | Two independent objects |
| Two aliases referring to one BMI270 | BMI270 | One object shared by both aliases |

Features are additive implementation availability, not mutually exclusive
whole-HAL selection and not a feature per instance. Runtime `match MODEL`
selection is unnecessary for fixed hardware; each generated instance binds
concretely at build time. Addresses remain ordinary instance configuration
unless a separate type-level need justifies otherwise.

Runtime hardware detection is an explicit opt-in policy with a declared candidate
set. Enabling two implementations for two known devices must not enable detection.
The existing `probe` feature means instrumentation/qualification, not discovery.

For a minimal production profile, verify that unused driver packages are absent
from the target dependency graph, then inspect linked code and data. Account for
Cargo feature unification and intentional evaluation builds. Do not claim size or
performance gains without measurements; a smaller selected graph is only one
part of the evidence.

## Permanent device objects and temporary sessions

Provide one actual `static` object for every device in the active instance set. Its
private storage contains immutable identity/configuration, persistent instance
state and any ownership/fault state required by its capability. Initialize hardware at boot or first
acquisition according to the documented policy; compile-time allocation does
not perform I/O.

Applications use catalogue accessors. The generator validates declared endpoint
claims and creates one object per declaration; generated aliases share that object.
The HAL rejects overlapping acquisition through each object's runtime state.
The safe public construction APIs for
[IMU](../hal/imu/src/platform/nuttx/instance.rs),
[GNSS](../hal/gnss/src/platform/nuttx/mod.rs) and
[battery](../hal/battery/src/platform/nuttx/mod.rs) exist for platform wiring and
HAL qualification. Handwritten factories can use those constructors to create
two objects for the same endpoint, each with independent ownership state.
The sealed IMU/GNSS `Device` traits restrict new trait implementations, but do not
prevent duplicate use of an existing public constructor. LED, display, touch,
audio and camera keep their configured objects private and expose references
to those objects.

Repository [architecture checks](../tools/check-architecture.py) reject
construction-module use above the HAL.
`cargo nxrs build` also checks Rust source in the selected production path-package
graph, including external consumers and renamed or grouped imports. HAL capability
packages and catalogues whose declarations match the resolved profile are allowed
to use construction. Merely declaring catalogue metadata does not grant access.
Like the repository audit, this check reserves `construction` paths and imports
in consumer source, including a local module with that name; it does not resolve
Rust names. It does not expand macros, inspect generated consumer code, or reserve
resources against native callers. Catalogue factory code remains
responsible for using the prepared declarations and their resource bindings.
The check adds no firmware state or runtime work.

Avoid copyable `const DeviceSlot` values and statics
hidden inside generic functions: Rust defines one such generic-scope static,
not a separate allocation for each monomorphization.

Shared references to a device may be copied without acquiring it. For exclusive
capabilities, the acquisition lease is non-Clone. Both competing `open()` calls
can compile; the provider reports `Busy` at runtime for competing use. An
unfinished cleanup can instead report its cleanup error. Audio streams acquire
in their worker and report startup errors through the stream. A different
device can be acquired independently.
Fault/poison state belongs to the affected device, including partial startup,
IRQ registration rollback and IRQ unregister failures.

| Check | What it enforces |
| --- | --- |
| Build preparation | Validates declared devices, aliases and known endpoint conflicts; generates one object per selected physical device |
| Rust type checking | Enforces the handle's move, borrow and type rules; does not prove that two calls cannot acquire the same physical endpoint |
| Runtime acquisition | Checks the configured object's ownership state and retains ownership through its required cleanup |
| Repository architecture checks | Reject native paths, target selection and device construction in app/service code |
| Product build source check | Reject reserved construction paths and imports in selected local production consumers, including external apps and services; allow HALs and the selected catalogue |

Keep the `imu::Session` contract:
cancellation, observable terminal failure, dropped-event accounting, completion
and explicit join. A permanent device is a separate concept. Session Drop
requests cancellation without
blocking; it must not free the lease while a worker or callback can still touch
hardware or instance state.

IMU retains ownership through terminal-event delivery and sink destruction, then
destroys its driver/resources before releasing the lease. A later acquisition
cannot overlap the previous session's callbacks or final events. Session Drop
requests cancellation; it does not establish that retirement has completed.

Opaque means private representation. It does not require `dyn` dispatch, a
vtable, heap boxing or a heterogeneous runtime registry. Private typed instances
and named accessors returning an opaque implementation can preserve static
dispatch. The implemented IMU API is `Device`, `device::imu::primary_imu()` and
`device::imu::<name>()`; its `Instance<S, R>` fields stay private. A uniform collection
of unlike devices needs a separately reviewed dispatch/storage choice. Preserve
the generic typed callback contract without silently boxing sinks.

The static-storage guarantee must cover the declared permanent instance state.
A static descriptor plus a lease atomic alone is not proof that driver state is
static. Inventory actual state, buffers and ownership. Worker stacks, session
queues and remaining OS/backend allocations need separate memory accounting;
this decision does not replace the std thread/event model with a heap-free runtime.
IMU stores its concrete driver, applied settings, readiness state, tracing and
lease in the static slot. Initialization temporaries and transaction scratch
buffers use stack space; threads, cancellation Arcs and native descriptors retain
their existing allocation costs. Typed resource-opening and initialization callbacks run
once per acquisition; sample processing and ordinary sinks use static dispatch.

## Resource identity, sharing and enforcement

Canonicalize physical endpoint identity using the available resource metadata.
Two logical resource names for the same bus/address must not create independent
device owners. Reject duplicate device declarations for one endpoint; express
legitimate aliases as aliases referring to one device. Detect exclusive IRQ/CS and
pin claims where metadata supports that proof, including console/UART conflicts.
State the limits when BSP metadata or path aliases cannot establish identity.
Normalizing path spelling does not prove that two different native paths reach
different hardware. These checks cover the declared graph and known BSP mapping.

| Resource | Ownership and sharing policy |
| --- | --- |
| UART | Normally one protocol-session owner per port; sharing requires an explicit multiplexer |
| I2C | Share controller transactions; keep one configuration/acquisition owner per bus/address |
| SPI | Own the device/chip select; preserve bus configuration, select and transfers for the whole transaction |
| GPIO/IRQ | Own configuration and notification lifetime; share observations only through explicit supported semantics |

Device exclusivity is not whole-bus exclusivity. Verify the OS/controller's
transaction serialization before adding a Rust mutex. Prefer qualified existing
reservation and transaction facilities. Descriptor lifetime, physical resource
reservation, device/session ownership and transaction atomicity are separate
guarantees. Rust cooperative ownership does not exclude arbitrary native code,
another process or another independently linked image.
Direct native opens do not consult the Rust ownership flag; the native driver's
policy determines whether they succeed. The current guarantee is one active
owner through each configured exclusive NXRS object. See
[NuttX paths and device ownership](nuttx-device-access.md#paths-and-device-ownership)
for the native contract and the costs that remain underneath it.

Preserve rollback, quarantine, cancellable waits, bounded typed delivery and
retained terminal faults. ISR code only performs qualified bounded notification;
no allocation, service callbacks or std/Crossbeam channel operations in ISR
context. Shared bus extraction still requires real consumers of the same
protocol; this work does not add a generic resource manager.

## Portability and the Zephyr comparison

Product configuration knows the chip and endpoint. Application/service logic
knows the capability, its requirements and the logical alias. Switching hardware
changes configuration and the selected implementation while preserving portable
policy. The HAL must report accepted rate/range/timing and reject unsupported
requirements; a common API does not make different sensors physically identical.
Coordinate frames, calibration and timestamp meaning remain explicit contracts.

Zephyr separates reusable hardware descriptions from software support. Its
[devicetree inputs](https://docs.zephyrproject.org/latest/build/dts/intro-input-output.html)
and [Kconfig choices](https://docs.zephyrproject.org/latest/build/dts/dt-vs-kconfig.html)
serve different purposes:

| Input | Reuse it provides |
| --- | --- |
| SoC `.dtsi` | Common controller, register and interrupt descriptions shared by boards |
| Board `.dts` | Board wiring and installed components using those SoC definitions |
| `.overlay` | Product selections and changes without copying the board description |
| YAML binding and `compatible` | Required properties and types for matching hardware; validation does not implement a driver |
| Logical alias | A stable application role that can select a different device on another board |
| Kconfig and driver code | Software support and code that create enabled device instances from generated properties |

The build produces the resolved `zephyr.dts` and C definitions. Drivers use those
definitions to create their configuration, state and device objects; ordinary
access does not parse the tree at runtime. A node alone does not ensure its driver
is built. See [device instantiation](https://docs.zephyrproject.org/latest/build/dts/howtos.html)
and [missing-driver errors](https://docs.zephyrproject.org/latest/build/dts/troubleshooting.html).

`DEVICE_DT_GET(DT_ALIAS(primary_imu))` obtains a static device address.
`device_is_ready()` checks initialization, without reserving the device.
The shared pointer is not an exclusive owner. For example, Zephyr's
[sensor Fetch/Get contract](https://docs.zephyrproject.org/latest/hardware/peripherals/sensor/fetch_and_get.html)
requires caller locking for concurrent fetch/get operations; most such drivers
do not provide exclusivity across those calls. Driver and bus locking must be
evaluated for the operation's lifetime. Common subsystem APIs normally use
function-pointer tables; static identity alone does not prove zero dispatch or
linked-code cost. See the [device driver model](https://docs.zephyrproject.org/latest/kernel/drivers/index.html).

NXRS profiles, overlays, driver bindings, selected Cargo features and generated
names provide related reuse. A board can change an IMU's bus/address, or select
another supported IMU, while its app still uses `device::imu::primary_imu()` and
the same required capability contract. Several physical instances reuse one driver
implementation; several aliases of one instance share its state. Zephyr permits
devicetree use in applications; NXRS keeps hardware choices in configuration and
wiring below the portable app/service boundary.

This is not full devicetree support or a complete hardware hierarchy. Reusing a
Zephyr `.dts` does not by itself configure a NuttX BSP or register its drivers.
Keep one source for each hardware setting and qualify native support; adopting
DTS syntax or a second runtime registry is not required for these reuse benefits.

Source portability, identical firmware binaries and support across operating
systems are separate properties. This decision claims a portable source/API
boundary, with product-specific compilation. QNX's userspace driver model remains
comparative context; it does not establish NuttX ownership, ABI or timing.

## Extension and remaining qualification

IMU and GNSS use shared generated-input delivery, package-specific compiler/link
integration, additive driver/resource features and canonical static instances.
Common identity, alias and physical-claim checks must remain independent of
capability-specific acquisition and configuration. A build-only third-capability
fixture exercises the shared construction convention; it does not add a
production HAL or qualify another class of hardware.

Further capabilities need their own portable contract, typed construction and
runtime qualification. Reuse the common instance mechanism when the capability
has permanent physical identity, and add resource kinds only for an actual
supported construction need. Preserve sensor defaults, simulation/qualification
separation and portable service behavior. Keep camera/radio migrations separately
scoped.

The follow-up plan and issue retain negative ownership/alias cases, failure
isolation, shared-bus witnesses, Cargo graph and binary evidence, fresh/concurrent
generation and detached-consumer tests as acceptance gates. Target link maps,
memory measurements and physical concurrency/transport measurements must identify
the exact revision and configuration tested. Host graph and factory witnesses do
not replace those measurements. Architecture checks enforce the shared generator,
typed construction and per-instance ownership without weakening dependency,
native-boundary or lifecycle coverage.

## Language and build references

- [Cargo features and optional dependencies](https://doc.rust-lang.org/cargo/reference/features.html)
- [Cargo build-script scope and outputs](https://doc.rust-lang.org/cargo/reference/build-scripts.html)
- [Rust static allocation and generic-scope rules](https://doc.rust-lang.org/reference/items/static-items.html)
