# Declarative builds and static device instances

Named IMU, GNSS, battery, LED, display, touch, audio and camera access is implemented. [Issue
#246](https://github.com/yongkyuns/nxrs/issues/246) and the [qualification
checklist](peripheral-composition-plan.md) track the remaining integration and physical tests.

A product can refer to one sensor by more than one logical name. Both names
need to reach the same configured device so they share its acquisition state.
This design explains how the build creates those physical instances and how
an application obtains one through a portable device interface. The
[profiles guide](../website/guide/profiles.md#device-instances) introduces the
application-facing distinction.

## Decision

HAL packages own runtime contracts and acquisition. The device catalogue crate owns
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

| Term | Meaning |
| --- | --- |
| Capability | Portable contract for an operation, observations, errors and lifetime |
| Implementation | Driver/OS code providing the capability |
| Resource | Controller or OS endpoint required by an implementation |
| Device | One configured physical instance |
| Alias | Logical name borrowing an existing device |
| Session | Temporary ownership of active use |

The active instance set includes devices whose capabilities are both bound and consumed in the
target Cargo graph. Inspecting a full profile, including declared records for a `none` provider,
does not activate target code. Generate only consumed drivers, native helpers and device
objects.

## Implemented shared sensor preparation

Shared tooling reads the driver-owned version 2 bindings and resolves compatible/bus pairs to
concrete driver types, typed resources and instance declarations. Optional implementation
features are activated through Cargo before compilation. See [declarative
configuration](#declarative-configuration-contract).

### Implemented IMU device access

`device::imu()` returns the default device; `device::imu::<name>()` returns a configured
instance or alias. The result is `&'static impl imu::Device`. One IMU is the implicit default;
multiple IMUs require `aliases.imu`. `secondary()` reports Unsupported if no second instance
exists. `Device::open` or `open_default` creates an exclusive session, and services receive a
selected reference through the portable API.

Each NuttX instance keeps its configured resource/initialization callbacks, concrete driver slot
and private Available/InUse/Faulted state. Retire the sink, driver and resources before
releasing the lease. Failed cleanup quarantines that device. Other physical instances can run
independently.

### Current coverage and remaining native endpoints

Native single-endpoint accessors and compatibility names share the existing HAL-owned static
object. Named access adds no worker or queue.

| Capability | Lifetime |
| --- | --- |
| IMU and GNSS | Exclusive acquisition session per configured sensor; joined cleanup permits reuse |
| Battery | One synchronous status request per device; competing requests return Busy |
| LED and display | Synchronous exclusive handle; one configured endpoint |
| Touch | One owner; Drop requests cancellation and join establishes worker, sink and descriptor retirement |
| [Audio](../hal/audio/README.md) | One capture endpoint; stream initialization reports through the worker; failed cleanup retains native resources for retry |
| [Camera](../hal/camera/README.md) | One capture endpoint; stop preserves the acquired handle; failed DMA retirement can retain ownership until reboot |

For native endpoints, existing `[capability].device` settings select the registered resource.
Composition v1 validates aliases and endpoint claims, while unversioned profiles retain default
accessors. The [`hardware`
report](../website/guide/profiles.md#inspect-a-profile-before-changing-it) lists declared
controller and alias relationships. It is a host report; there is no runtime device hierarchy.
[Issue #246](https://github.com/yongkyuns/nxrs/issues/246) tracks further coverage. Physical and
target resource qualification remain separate.

[Original detailed reference](https://github.com/yongkyuns/nxrs/blob/6b34010a7b47cf36c29c7fc016ed3c23c1396f87/docs/static-device-composition.md#implemented-shared-sensor-preparation).

<span id="current-implementation-and-migration-boundary"></span>

## Construction requirements

Use the shared renderer, driver-owned bindings, additive dependencies and canonical instances.
Preserve per-instance lifetime, resource identity and dependency boundaries when extending the
mechanism.

## Source and build ownership

| Owner | Responsibilities |
| --- | --- |
| `hal/<capability>` | Managed public contract, acquisition/lifecycle policy and OS resource integration; static LED, display, touch, audio and camera objects for named and default opens |
| `platform/device/` composition crate | Portable named accessors, concrete sensor/resource wiring, sensor static declarations and their Cargo dependencies |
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
does not move the source or device policy into the catalogue.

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
[composition README](../platform/device/README.md) shows registration and detached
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
dispatch. The implemented IMU API is `Device`, `device::imu()` and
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

Zephyr’s [devicetree](https://docs.zephyrproject.org/latest/build/dts/howtos.html) separates
controller descriptions, board wiring, overlays, compatible bindings and logical aliases.
Kconfig selects available driver code. NXRS uses corresponding profile, overlay, binding, alias
and Cargo mechanisms with NuttX-native BSP setup.

Both approaches can create statically allocated devices from configuration. In NXRS, named
device access borrows the configured object and exclusive acquisition checks its lifetime.
Hardware substitutions must preserve the application’s required capability semantics, accepted
rate, timing, units and coordinates. Application and service code remains portable while product
wiring selects the concrete driver.

Use board Kconfig and BSP registration as the native source of truth. A Zephyr description alone
cannot register a NuttX device. See [peripheral composition](peripheral-composition.md) for the
implemented schema.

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
