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
[implementation and qualification plan](peripheral-composition-plan.md).

See [static-device composition](static-device-composition.md) for the canonical object and lease
contract and [profiles and overlays](../website/guide/profiles.md) for the build workflow.

## Ownership

Applications consume capabilities. Profiles assemble their implementations from
operating-system resources and reusable peripheral drivers where needed. Prefer
Rust std operations on NuttX POSIX endpoints before introducing custom access.

<figure class="architecture-art">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="assets/nxrs-interface-boundaries-dark.svg">
    <img src="assets/nxrs-interface-boundaries.svg" alt="Applications and services use portable capability contracts or Rust std. Capability providers use the needed driver, resource adapter or operating-system support." loading="lazy">
  </picture>
  <figcaption>A capability owns resources and lifecycle. NuttX remains responsible for controller setup, pins, DMA and interrupt entry. <a href="assets/nxrs-interface-boundaries.svg">Open SVG</a>.</figcaption>
</figure>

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

<figure class="architecture-art">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="assets/nxrs-profile-composition-dark.svg">
    <img src="assets/nxrs-profile-composition.svg" alt="A profile and ordered overlays resolve resources, device instances and aliases. Resource bindings supply native settings; generated device and alias accessors refer to canonical instances." loading="lazy">
  </picture>
  <figcaption>BSP resource resolution derives both Kconfig for NuttX bring-up and Rust bindings that open the registered endpoints. Configuration cannot invent missing BSP support. <a href="assets/nxrs-profile-composition.svg">Open SVG</a>.</figcaption>
</figure>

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
[static-device contract](static-device-composition.md#permanent-device-objects-and-temporary-sessions)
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
preparation](static-device-composition.md#preparation-and-generated-input-handoff).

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

The [shared preparation
contract](static-device-composition.md#preparation-and-generated-input-handoff) defines typed
generation, build identity and Cargo selection. The common renderer generates one canonical
physical object and named accessors per active device. Native endpoints reuse existing HAL
objects. [Current
coverage](static-device-composition.md#current-coverage-and-remaining-native-endpoints)
identifies the supported capabilities.

Driver bindings use renamed optional path dependencies registered in the catalogue. Additive
chip and resource features follow consumed capability requirements. The registered BSP mapping
produces effective Kconfig and concrete endpoints from the same resource selection. The
[composition README](../platform/device/README.md) demonstrates registration and product-owned
catalogues. Verify resolved graph and linked target closure before claiming unused drivers are
excluded.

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

## Sources and compatibility boundaries

Composition borrows bindings, overlays and aliases from [Zephyr
devicetree](https://docs.zephyrproject.org/latest/build/dts/bindings.html). NuttX continues to
own BSP configuration and registration. Reuse
[embedded-hal](https://docs.rs/embedded-hal/1.0.0/embedded_hal/) for bus and pin semantics and
Rust std for ordinary I/O. [Protected NuttX
execution](https://nuttx.apache.org/docs/latest/guides/protected_build.html) requires explicit
native ABI and timing qualification.
