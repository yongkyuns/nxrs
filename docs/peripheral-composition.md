# Peripheral composition architecture

Two board revisions can expose the same named sensor to an application even
when they wire it differently. A profile records those physical choices. Ordered
overlays adjust them, and build preparation checks the complete result before
generating the device construction. A named profile and its ordered overlays
resolve to one validated composition.
Hardware profiles bind IMU and GNSS aliases to concrete sensors and NuttX
resources. The simulation profile binds those aliases to one shared scenario.
Shared build preparation verifies package declarations and generates typed IMU
and GNSS instances. Small HAL Cargo adapters invoke that
shared path and preserve provider/native build integration. See the
[implementation and qualification plan](peripheral-composition.md#composition-qualification).

See [static-device composition](peripheral-composition.md#static-device-composition) for the canonical object and lease
contract and [profiles and overlays](../website/guide/profiles.md) for the build workflow.

## Ownership

Applications consume capabilities. Profiles assemble their implementations from
operating-system resources and reusable peripheral drivers where needed. Prefer
Rust std operations on NuttX POSIX endpoints before introducing custom access.

See [HAL boundaries](hal-platform-architecture.md#required-implementation-boundaries) for the interface diagram.

| Provider operation | Existing resource interface |
| --- | --- |
| Ordinary files and networking | `std::fs`, `std::io` and `std::net` reach NuttX VFS or sockets |
| Chip/protocol traffic over a UART | `std::io` streams reach the registered NuttX UART endpoint |
| Bus transactions and GPIO semantics | `embedded-hal` adapters reach NuttX bus and GPIO controls |
| Controls or radio operations not expressible through std | Minimal private native bindings reach the device controls or radio SDK |

| Owner | Responsibility |
| --- | --- |
| NuttX BSP and configuration | MCU pins, controller initialization, kernel drivers and resource registration |
| Resource adapter | Implement the required Rust resource interface using an owned OS resource |
| Peripheral driver | Supported chip settings and resource bindings, initialization, register/FIFO protocol and direct implementation of a shared device contract where applicable |
| Shared peripheral contract | Synchronous device configuration, physical measurements, buffering semantics and errors; no runtime or resource construction |
| Capability HAL | Stream metadata, readiness, acquisition, delivery, cancellation and recovery |
| Device catalogue | Named portable accessors and concrete driver/resource construction; no acquisition policy |
| Profile resolver | Resolve BSP resources into NuttX configuration and Rust endpoint bindings, validate devices and aliases, then select construction code |

Reusable chip drivers belong in ordinary Cargo packages under `driver/`. They
expose sensor-specific APIs and have no dependency on HALs, services, profiles or
the build controller. Retain reviewed upstream libraries and local corrections.
An extracted BMI270 driver continues to use the pinned `bmi2` implementation.

`driver/peripheral::imu` defines a small shared device contract. BMI270 and
LSM6DSO implement it directly, alongside their chip-specific APIs. Drivers resolve
unit-based requirements using their supported settings, decode measurements into
SI units and report device errors. The HAL reexports the configuration types,
adds reception timestamps and sequence numbers, and maps device failures into its
own lifecycle error vocabulary. Constructors and optional chip qualification
controls stay in the device catalogue’s NuttX factory. Shared acquisition accepts a
constructed `peripheral::imu::Imu`, without a chip-construction trait or wrapper.

Buffering is explicit: FIFO retains ordered hardware measurements; latest-value
reads can lose intermediate samples without detection. The current IMU acquisition
path admits FIFO implementations only. Neither mode promises lossless delivery
under overload. Wake signals are hints, and the driver must inspect actual data.
Chip filters, FIFO tags and other specialized controls remain chip-specific.

The HAL supplies acquisition execution and lifetime policy. Its `imu::Session`
and `gnss::Session` contracts describe active use, distinct from the synchronous
device operations in the chip drivers. Reuse `nxrs-acquisition` and typed Rust
functions or closures for execution. That helper shares worker code, not a
scheduler. Execution resources are an explicit implementation choice; other
driver protocols may need their own runtime. Introduce a private shared protocol
only when multiple implementations actually need the same operations.

## Source organization

| Source | Responsibility |
| --- | --- |
| `driver/peripheral/` | Synchronous device contracts |
| `driver/bmi270/`, `driver/lsm6dso/`, `driver/ubx/` | Chip protocols and binding declarations |
| `driver/i2c/`, `driver/spi/`, `driver/gpio/` | NuttX resource adapters |
| `hal/imu/`, `hal/gnss/`, `shared/acquisition/` | Acquisition, metadata, lifetime and shared readiness |
| `platform/device/` | Concrete typed construction |
| `platform/nuttx/<family>/<board>/` | Profiles and BSP resource mappings |
| `tools/build-support/`, `tools/build/` | Shared validation, generated inputs and build orchestration |

Chip drivers depend on resource traits; HALs depend on the shared device contract. Catalogue
wiring imports concrete drivers. The [HAL
architecture](hal-platform-architecture.md#source-organization) defines module and native
ownership.

## Use existing Rust resource interfaces

Select the interface for each operation in this order:

1. Use qualified Rust std APIs wherever they express the NuttX operation. Open
   UART endpoints with `std::fs::OpenOptions` and transfer bytes through
   `std::io::Read`/`Write`; use `std::net` for IP data. A profile resource can
   resolve to an owned `File` without a new resource trait or driver package.
2. Add thin private bindings for controls absent from std: termios configuration
   and restoration, cancellable readiness, device ioctls and native radio calls.
   Opening a POSIX device node does not make all of its controls std operations.
   Preserve Rust ownership, deadlines, rollback and joined cleanup around them.
3. Use existing embedded-hal contracts for operations such as I²C transactions,
   SPI chip-select sequencing and GPIO access. Resource adapters implement these
   semantics over NuttX. Qualify repeated starts, bus exclusion, completion,
   transfer limits and errors; a generic byte stream cannot express them all.
4. Add a reusable Nxrs driver when chip or protocol behavior belongs in Rust.
   A GNSS protocol can consume `Read`/`Write`; an IMU can consume `I2c` or
   `SpiDevice`. No driver needs a no_std requirement solely for this architecture.

These choices apply per operation: one provider can combine std data transfer
with native configuration. Use `embedded-io` only where an actual dependency
requires its interface. A worker or executor requires an execution need.
Paths and profile names stay in construction; drivers receive usable resources.
See [NuttX device access](nuttx-device-access.md) for native-boundary requirements.

Borrow declarative bindings, ordered overlays and logical aliases from
[Zephyr's devicetree approach](https://docs.zephyrproject.org/latest/build/dts/howtos.html).
NuttX BSP/Kconfig remains authoritative for pins, controller initialization and
device registration. Composition records dependencies and ownership constraints;
they do not require a runtime chain of alias, device and resource wrappers.
Version 1 models IMU/GNSS with a bus and optional interrupt wiring, and derives
native LED, display, touch, audio and camera endpoints from their existing
capability settings.
Declarations for composite devices needing several typed resources remain
future schema work.

## Profile composition v1

Retain the existing TOML profiles and NuttX BSP selection. Add a versioned
composition section to describe Nxrs-managed peripherals above NuttX resources.
The profile is the single product input for resource selection and wiring.
Each NuttX board directory contains `resources/<native-board-id>.toml`, which maps supported BSP bindings to registered
paths, required Kconfig and native pin-setting symbols. After inheritance and overlays,
the resolver derives both NuttX configuration and typed Rust endpoint bindings.
The mapping and every input are hashed for Cargo freshness and build receipts.
NuttX retains its existing controller initialization and endpoint registration.

See the [configuration guide](../website/guide/profiles.md#configuration-responsibilities) for the profile-to-device diagram.

Select `binding` and supply its declared native pin symbols in the resource's
`kconfig` table. Do not repeat `kind`, `/dev` paths or the binding's fixed Kconfig
requirements in the product. The mapping derives UART baud
configuration from the same `baud` consumed by Rust. Explicit Kconfig remains
available for OS settings, buffers and timing budgets. Conflicting explicit or
diagnostic settings fail. The build checks the effective configuration after
`olddefconfig`, including disabled settings omitted by Kconfig.

The initial mappings cover CoreS3 I²C0/1 and UART1, and DevKit I²C0/1, its
configurable GPIO IRQ and SPI2. CoreS3 UART1 keeps UART0 enabled and uses the USB
console so `/dev/ttyS1` cannot change identity. The CoreS3 mappings for sensor
buses reject SPI selection; the display profile configures its dedicated SPI
bus separately. Adding a binding requires checking BSP registration;
an entry cannot create missing bring-up support. Pins claimed by declared
resources must not conflict. A GPIO interrupt can explicitly observe a PWM
output on the same pad using `readback-of` when the BSP supports this route.
Other board peripherals, electrical suitability
and hardware operation still require board qualification. Acquisition verifies
endpoint availability and chip identity.

### Reuse NuttX pin configuration

NuttX owns MCU pin encoding and electrical setup. Nxrs uses existing Kconfig
symbols for configurable pins and leaves fixed wiring in native board headers
and initialization. It does not maintain a GPIO-controller catalogue, pinctrl
states, mux encodings or an inventory of every valid pin combination.

~~~toml
[resources.sensor_bus]
binding = "i2c0"
kconfig = { ESP32S3_I2C0_SDAPIN = 8, ESP32S3_I2C0_SCLPIN = 9 }
frequency = 400000

[resources.imu_irq]
binding = "gpio_irq"
kconfig = { ESP32S3_DEVKIT_GPIO_IRQ_PIN = 16 }
~~~

These are native ESP32-S3 GPIO numbers: `16` means GPIO16, not pin 16 on an
unspecified port. Each mapping identifies its native `pin-namespace` and lists
only the `pin-settings` needed by its registered resources. Symbols for another
controller, missing settings and noninteger values fail resolution. Claims in
that namespace, including declared fixed BSP reservations, must not conflict.
Reuse of the same bus setting is permitted. Port/mux selections defined in a
NuttX board header stay there; do not flatten port-local numbers into this space.

An overlay replaces a resource's `kconfig` table as a whole. Native settings are
recorded in the resolved report and hardware semantic digest; changes invalidate
build inputs even when the Rust endpoint path stays the same. NuttX evaluates
its own symbol ranges and dependencies, and the build rejects effective settings
that differ from the requested ones. This does not prove package availability,
board electrical suitability or conflicts with undeclared hardware.

The existing NuttX I²C setup fixes pull-ups/open-drain. DevKit IRQ registration
fixes rising-edge/pull-down behavior required by the current GPIO adapter.
Additional electrical modes require native support and adapter qualification.
NuttX supports [configuration includes and fragments](https://nuttx.apache.org/docs/latest/quickstart/configuring.html#reference-configuration)
for board variations; extending Nxrs does not require a separate pinctrl runtime
or DTS parser. The normal build applies these profile selections to the selected
NuttX board configuration and retains effective-configuration verification.

The following fragment replaces the IMU portion of a complete CoreS3 profile.
Its existing board, target, GNSS and Kconfig configuration still applies.

~~~toml
[composition]
version = 1
mode = "hardware"

[resources.sensor_bus]
binding = "i2c0"
kconfig = { ESP32S3_I2C0_SDAPIN = 12, ESP32S3_I2C0_SCLPIN = 11 }
frequency = 400000

[devices.imu]
compatible = "bosch,bmi270"
bus = "sensor_bus"
address = 0x68

[devices.imu.wake]
kind = "periodic"
~~~

The `[hal] imu = "nuttx"` binding selects NuttX integration for this capability.
The device's `compatible` selects the sensor. The capability API owns ODR and
full-scale requests. The device is named `imu`, so firmware can access it through
`device::imu::imu()`. This single-IMU profile needs no alias;
`device::imu().open_default(sink)` acquires that same device.

Composition v1 requires declared native resource bindings, devices and aliases. Retired legacy
resource, pin, role and physical device settings fail resolution with migration guidance. A sole
device supplies its capability’s default; several require an explicit default alias.

For wired hardware, replace the whole wake table with `kind = "interrupt"` and
`resource = "imu_irq"`. On DevKit, use the `gpio_irq` resource declaration above;
the binding selects rising-edge registration and
`/dev/gpio2`. V1 admits the
existing interface shape with host witnesses. Additional polarities and masking modes
require provider support. A periodic wake derives its interval from the accepted
sensor ODR. An interrupt acquisition failure remains an error. The M135 stock
module uses periodic wakes because its interrupts are unwired.

Device names identify configured instances: `[devices.imu]` generates
`device::imu::imu()`. Names use lowercase snake case; `self`, `super` and
`crate` are reserved. Each physical IMU has one canonical static object with its
own driver storage and ownership/fault record. `aliases.imu` selects
`device::imu()` for default acquisition. This accessor still selects the default
when a different physical device is named `imu`. Additional
`imu_<name>` aliases generate `device::imu::<name>()` accessors:

```toml
[aliases]
imu = "imu"
imu_navigation = "imu" # alias of primary
imu_backup = "spare"     # separately declared device/endpoint
```

Names and alias accessors share one namespace. A name may refer to only one
device; redundant aliases for the same device are emitted once. Use
`aliases.imu` to select the device returned by `device::imu()`. Changing an alias in an
overlay preserves direct device names and never creates another device owner.

Applications import `imu::Device` and call `device.open(config, sink)` or
`device.open_default(sink)`. References do not acquire hardware. Different devices
may acquire independently; aliases share Busy/fault state until the prior worker,
terminal delivery, sink and resource cleanup retire. GNSS follows the same
ownership pattern through `device::gnss::primary_gnss()` and
`gnss_<name>` aliases. The OS/resource adapter retains transaction serialization
for a shared bus. See the
[static-device contract](peripheral-composition.md#static-device-composition-permanent-device-objects-and-temporary-sessions)
for lifecycle, opacity and storage requirements.

## Bindings and overlays

A binding describes a supported compatible/bus combination, allowed addresses,
bus frequencies and readiness modes. IMU declarations live in each chip driver's
`bindings.toml`; supported sampling rates and ranges remain in the Rust driver.
Product profiles choose the actual bus, address and interrupt endpoint. NuttX
owns physical pin assignment and device registration.

Drivers declare version 2 binding files in `package.metadata.nxrs.bindings`
and their capability in `package.metadata.nxrs.device`. The composition crate
registers each driver as a renamed optional NuttX path dependency. The
loader records the declared manifests and binding files and rejects ambiguous
matches. Product builds enable the dependency alias's Cargo feature for
consumed devices. See the [driver registration example](../platform/device/README.md).

Build-only resolution selects a checked-in constructor. Profiles cannot supply
Rust paths or executable code. Unknown models and unsupported buses fail.
The implementation identifier names a type exported by the driver.
Resolution loads those declarations for explicit `[hal]` capabilities, including
`"none"` entries used to validate unselected devices. A physical device whose
capability is absent from `[hal]` has no admitted catalog and fails validation.
Build support has no compile-time inclusion of sibling HAL catalogs.
Profile inspection and build dry runs report the normalized graph, profile
sources, catalog paths and exact package input hashes under `resolved-composition`.

Use repeatable `--overlay` arguments with `cargo nxrs profile` and
`cargo nxrs build`, or declare an ordered `overlays` list in a named profile.
Resolution merges ancestor profiles, the child profile, the declared overlays
from ancestor to child, and then command-line overlays in argument order.
TOML overlays contain changes only and cannot recursively include overlays or
change the target, BSP, execution OS or composition mode. A TOML overlay can
also add `[kconfig.values]` requests, an initially
unbound `[hal]` binding, or `[console]` settings without a composition. See
[Profiles and overlays](../website/guide/profiles.md#apply-an-overlay). Other
profile field changes require a named profile. Declared paths resolve
against the profile file. Command-line paths resolve against the selected
workspace root. See [NuttX configuration](build-system.md#nuttx-configuration).

The resolved report records ordered source hashes, setting sources, semantic graph/target
identity and input fingerprints. `cargo nxrs build` passes the validated `resolved-profile.json`
and prepared inputs to Cargo. See [build
preparation](peripheral-composition.md#static-device-composition-preparation-and-generated-input-handoff).

Apply the following merge rules in order.

1. Merge named resource/device maps by ID and property. Scalars and arrays replace
   the preceding value. Explicit `remove-devices` and `remove-resources` lists
   remove existing IDs. Reject unknown removals and same-overlay remove/update.
2. A change to `compatible` replaces the entire device record. A change to resource
   `binding` replaces the entire resource record. Require all new mandatory fields.
   The wake table is always replaced as a unit. This prevents stale chip-specific
   settings and IRQ references from surviving a replacement.
3. Alias assignments replace explicitly. Remove an alias through `remove-aliases`.
   Removing its device alone leaves an invalid reference until repaired.
4. Validate the fully merged graph. Record override provenance, input content
   hashes and ordering. Intentional later overrides are deterministic. Malformed
   inputs and conflicting final resource claims fail with source locations.

An LSM6DSO overlay can replace the sensor while retaining the device name `imu`.
The NuttX binding supports periodic FIFO drains.
The driver reports its nominal rate as 104 Hz at the default setting.
The CoreS3 replacement overlay qualifies compilation only. A board with
the declared bus and replacement sensor is needed for physical measurements.

~~~toml
[devices.imu]
compatible = "st,lsm6dso"
bus = "sensor_bus"
address = 0x6a

[devices.imu.wake]
kind = "periodic"
~~~

This example becomes buildable only after LSM6DSO has its driver, IMU
implementation, binding and tests. Overlays describe the attached hardware.
They do not add support for an unimplemented device.

A GNSS alias references a receiver on a UART resource. The UART supplies its
NuttX device path and baud rate. The receiver compatible selects the reusable
UBX driver. The HAL owns event delivery and configuration rollback.

~~~toml
[resources.receiver_uart]
binding = "uart1"
kconfig = { ESP32S3_UART1_TXPIN = 17, ESP32S3_UART1_RXPIN = 18 }
baud = 921600

[devices.navigation]
compatible = "u-blox,neo-m9n"
bus = "receiver_uart"

[aliases]
gnss = "navigation"
~~~

Validate missing references, disabled/removed required devices, incompatible
alias assignments, duplicate physical endpoint/address claims, exclusive IRQ/CS
claims and invalid resource requirements. Shared I2C buses are valid. Conflicting
speed declarations for the same physical endpoint fail in v1. Any provider
dependencies used for initialization must be acyclic. Physical pin conflict
proof depends on the NuttX BSP's available metadata and target checks. A pathname
alone cannot establish electrical correctness.

Both IMU drivers also accept SPI through the same normalized device contract.
An SPI resource selects a supported BSP `binding`, native pin settings and `frequency`;
its device declares `chip-select` and `spi-mode`, with no I²C `address`. Driver
bindings admit modes 0/3 and 1/4/8 MHz. Duplicate path/chip-select claims fail,
including aliases of the same path. A selection index means NuttX
`SPIDEV_USER(index)`, whose physical mapping belongs to the BSP.

For a same-chip transport change, remove the old device, introduce the SPI
binding under a new ID and point `aliases.imu` at it. This uses the existing
overlay rules without implicitly discarding stale address fields. See the
[BMI270](../tests/nuttx-std/imu-qualification/overlays/bmi270-spi.toml) and
[LSM6DSO](../tests/nuttx-std/imu-qualification/overlays/lsm6dso-spi.toml) examples.
These DevKit overlays derive SPI2 registration and CS/SCK/MOSI/MISO pins
10/4/5/6. They use the BSP's fixed single CS (`SPIDEV_USER(0)`). CoreS3 rejects
these overlays through its sensor bus mappings. The acquisition loop
and consumer API are unchanged; physical SPI qualification remains pending.
The [SPI resource limitations](../driver/spi/README.md) still apply.

## Construction and Cargo

Resolve devices and resources before Cargo compiles the target graph. The declared driver and resource features must follow the consumed capabilities. The following sections describe generation and ownership.

<span id="static-device-composition-declarative-builds-and-static-device-instances"></span>
<span id="static-device-composition"></span>
<span id="static-device-composition-decision"></span>
<span id="static-device-composition-terms"></span>
<span id="static-device-composition-construction-requirements"></span>
<span id="static-device-composition-language-and-build-references"></span>

## Static device construction and lifetime

<span id="static-device-composition-implemented-shared-sensor-preparation"></span>

### Implemented shared sensor preparation

Shared tooling reads the driver-owned version 2 bindings and resolves compatible/bus pairs to
concrete driver types, typed resources and instance declarations. Optional implementation
features are activated through Cargo before compilation. See [declarative
configuration](#static-device-composition-declarative-configuration-contract).

<span id="static-device-composition-implemented-imu-device-access"></span>

#### Implemented IMU device access

`device::imu()` returns the default device; `device::imu::<name>()` returns a configured
instance or alias. The result is `&'static impl imu::Device`. One IMU is the implicit default;
multiple IMUs require `aliases.imu`. `secondary()` reports Unsupported if no second instance
exists. `Device::open` or `open_default` creates an exclusive session, and services receive a
selected reference through the portable API.

Each NuttX instance keeps its configured resource/initialization callbacks, concrete driver slot
and private Available/InUse/Faulted state. Retire the sink, driver and resources before
releasing the lease. Failed cleanup quarantines that device. Other physical instances can run
independently.

<span id="static-device-composition-current-coverage-and-remaining-native-endpoints"></span>

#### Current coverage and remaining native endpoints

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

<span id="static-device-composition-current-implementation-and-migration-boundary"></span>

<span id="static-device-composition-source-and-build-ownership"></span>

### Source and build ownership

The [ownership table](#ownership) and [source organization](#source-organization) define each component’s responsibilities.

Remove custom HAL-local host emitters, `build/` generation modules and local
`build.rs` orchestration as capabilities migrate. Runtime implementations and
native ABI source remain with their owners. Moving C/Objective-C compilation
does not move the source or device policy into the catalogue.

Extend the existing pre-Cargo `configure_profile` path in the build controller.
Do not add a second deployment graph, generated application manifest, launcher,
arbitrary build plugin system or service/capability solver.

<span id="static-device-composition-declarative-configuration-contract"></span>

#### Declarative configuration contract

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

<span id="static-device-composition-preparation-and-generated-input-handoff"></span>

#### Preparation and generated-input handoff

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

<span id="static-device-composition-implementation-availability-and-static-selection"></span>

### Implementation availability and static selection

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

<span id="static-device-composition-permanent-device-objects-and-temporary-sessions"></span>

### Permanent device objects and temporary sessions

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

<span id="static-device-composition-resource-identity-sharing-and-enforcement"></span>

### Resource identity, sharing and enforcement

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

<span id="static-device-composition-portability-and-the-zephyr-comparison"></span>

### Portability and the Zephyr comparison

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
cannot register a NuttX device. See [Profile composition v1](#profile-composition-v1) for the implemented schema.

<span id="static-device-composition-extension-and-remaining-qualification"></span>

### Extension and remaining qualification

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

## Simulation and other operating systems

A simulation profile selects `composition.mode = "simulation"`; hardware profiles reject
simulated sources. Mixed fault injection uses an explicit `mode = "qualification"` test entry
marked `qualification-only`. Overlays cannot change mode.

The shared simulation engine owns seeded scenario state and logical time. Its HAL endpoints
observe the same scenario with exclusive leases, stable event keys, bounded loss and
reset-after-join behavior. Time starts after expected endpoints register. Independent app
workers still follow OS scheduling, so deterministic observations alone do not prove
deterministic application execution.

```sh
cargo nxrs build event_demo-simulation
target/build/event_demo-simulation/cargo/release/event-demo
```

Native host providers may supply the same contracts through OS APIs when supported. See [device
emulation](../website/guide/emulation.md) for higher and lower test boundaries.

[Original detailed reference](https://github.com/yongkyuns/nxrs/blob/6b34010a7b47cf36c29c7fc016ed3c23c1396f87/docs/peripheral-composition.md#simulation-and-other-operating-systems).

## Interrupts, protection and qualification

In protected builds, NuttX owns interrupt entry and MCU bus/DMA operations. An ISR
retains bounded readiness and wakes task-context acquisition. User Rust performs
sensor transactions through qualified OS interfaces. GPIO-controller
acknowledgement, sensor-status acknowledgement and interrupt rearming have
separate owners. Qualify edge coalescing, level handling and cancellation races.

Native ABI witnesses must cover userspace pointers, descriptor lifetime, ioctl
message layouts and any DMA buffer constraints. No ISR may call an application
sink, allocate or wait for queue space. Shutdown stops sensor production,
quiesces notifications and joins acquisition before releasing resources. Failed
initialization and failed cleanup retain the existing rollback/quarantine policy.

Measure interrupt-to-acquisition delay, bus wait, FIFO drain time, sample age,
loss, CPU time and memory on the same physical workload in flat and protected
builds. Define budgets from ODR, FIFO headroom and application deadlines before
measurement. Camera/network load belongs in a separate loaded comparison.
Hardware sensor timestamps and host reception timestamps must remain distinct.
Host tests and QEMU can validate behavior and ABI paths, but cannot qualify radio,
bus timing, physical IRQ wiring or worst-case device latency.

<span id="composition-qualification-peripheral-composition-qualification"></span>
<span id="composition-qualification"></span>

## Qualification

Use these gates when changing device construction, native access or physical timing claims. [Original implementation plan](https://github.com/yongkyuns/nxrs/blob/27043c54e2ef9cc38ffc76109df01768967257d8/docs/peripheral-composition-plan.md).

<span id="composition-qualification-s8--qualify-protected-execution-and-physical-deadlines"></span>

### Qualify protected execution and physical deadlines

Qualify each supported sensor and wake mode on a spare or explicitly authorized board. CoreS3 M135's unwired interrupt only qualifies the
periodic/FIFO path. Select an IRQ-wired fixture for interrupt evidence.

1. Inspect the pinned target's protected-build support and raw bus/GPIO interfaces.
   Build ABI witnesses for syscall pointers, ioctl layouts, buffer lifetime,
   interruption, cancellation and shutdown. Unsupported target mechanisms are
   blocking findings for the protected-mode claim.
   Run the [ESP32-S3 protected ABI test](../tests/nuttx-std/imu-protected/README.md)
   first. Collect its separate kernel and userspace link evidence, then boot it
   on an authorized DevKit and require the serial pass marker within the declared
   deadline. This test uses deterministic kernel test devices. Cross-build
   and boot the [Rust runtime test](../tests/nuttx-std/imu-protected/README.md#rust-runtime-witness)
   in both modes to check group-local TLS, cancellation and joined cleanup.
   The matrix below requires the Rust acquisition path and physical sensors.
2. Prepare bounded recovery and an independently verified baseline before changing
   firmware. Keep signing/enrollment/runtime secrets outside tracked artifacts.
3. Define workload, ODR, watermark, FIFO headroom and latency/loss budgets before
   measurement. Measure IRQ-to-worker and IRQ-to-transfer, bus wait, drain time,
   sample age, loss, CPU and memory in equivalent flat and protected images.
   Start with the [physical acquisition test](../tests/nuttx-std/imu-qualification/README.md)
   and enable its timing probe for the userspace stages. Keep the same firmware
   configuration across each flat/protected pair and retain a baseline without
   instrumentation to quantify the probe's overhead.
4. Repeat under declared camera/network load where authorized. Separate measured
   distributions/maxima from a proven worst-case bound. Report corrected device-clock sample acquisition timestamps separately from reception timing.
5. Restore the original firmware/session and verify recovery. Record exact heads,
   toolchain, NuttX revision, build mode, wiring and sanitized result artifacts.

Run the hardware matrix on the same declared wiring in both NuttX build modes.
Use the [physical acquisition fixture](../tests/nuttx-std/imu-qualification/README.md)
to prove sample flow and joined shutdown before collecting timing measurements.

| Sensor and wake | Physical setup | Required builds |
| --- | --- | --- |
| BMI270 periodic | CoreS3 and stock M135, or equivalent declared raw I²C bus | Flat and protected |
| BMI270 interrupt | BMI270 with INT1 connected to a registered rising-edge GPIO | Flat and protected |
| LSM6DSO periodic | LSM6DSO at the address declared in the replacement profile | Flat and protected |

For the protected test, verify `CONFIG_BUILD_PROTECTED=y` in the effective
configuration and record where the app runs. The pinned NuttX tree provides an
ESP32-S3 DevKit protected NSH configuration as a starting reference. Prepare
the equivalent raw resources for the selected fixture and prove the I²C/GPIO
path from the userspace app. [Pinned DevKit protected configuration](https://github.com/apache/nuttx/blob/2b5c0de5e933281c209f954a63b99cf10c132346/boards/xtensa/esp32s3/esp32s3-devkit/configs/knsh/defconfig)

Before each run, declare the exact bus speed, ODR, FIFO headroom, test duration,
load, and pass/fail bounds. Run at idle first, then apply the declared load.
Keep target cross-builds, QEMU mock execution and physical results separate.
A result counts toward this matrix only after the post-restore baseline passes.

Exit only for the combinations actually measured. If deadlines fail, locate the
delay before changing acquisition placement. A required kernel-side operation
must be reviewed as a specific resource mechanism with lifecycle evidence.

<span id="composition-qualification-static-device-follow-up"></span>

### Static-device follow-up

Preserve these acceptance requirements from the original D0–D5 sequence:

- Shared preparation generates typed bindings from driver declarations and the resolved profile. Track all inputs and reject stale, incompatible or cross-build results.
- The normal build activates only the driver and native helper dependencies used by the selected product. Additive optional driver features, external Cargo workspaces and detached consumers must continue to work.
- One canonical physical object per configured endpoint owns instance state. Aliases borrow the same object. Acquisition is exclusive until joined teardown; separate devices can progress independently through shared resources.
- Exercise real construction for more than one driver/bus configuration and more than one instance. Check unbound and mock contracts, failed startup, overload, teardown and re-opening.
- Verify concurrent builds, native ABI, actual linked driver closure, stack and heap cost. Preserve the physical qualification gate above. Host execution and target builds establish different evidence.

[Original static-device sequence and test commands](https://github.com/yongkyuns/nxrs/blob/27043c54e2ef9cc38ffc76109df01768967257d8/docs/peripheral-composition-plan.md#static-device-follow-up).

## Sources and compatibility boundaries

Composition borrows bindings, overlays and aliases from [Zephyr
devicetree](https://docs.zephyrproject.org/latest/build/dts/bindings.html). NuttX continues to
own BSP configuration and registration. Reuse
[embedded-hal](https://docs.rs/embedded-hal/1.0.0/embedded_hal/) for bus and pin semantics and
Rust std for ordinary I/O. [Protected NuttX
execution](https://nuttx.apache.org/docs/latest/guides/protected_build.html) requires explicit
native ABI and timing qualification.
