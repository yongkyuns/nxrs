# Device catalogue

The `nxrs-device` package provides `device::imu`, `device::gnss`,
`device::battery`, `device::led`, `device::display`, `device::touch`, `device::audio` and `device::camera`.
Applications select named devices and pass their HAL references to services. Enable the Cargo features
for the capabilities the application consumes. The build resolves compatible
drivers, resources and aliases from the profile. Each selected physical endpoint
has one static object; aliases share its ownership state.

The shared `src/` catalogue binds those objects and their resources at build time.
Board-specific configuration and native setup live in the corresponding board
directory. Reusable resource operations live under `driver/`, sensor lifecycle
and acquisition under `hal/`, and product behavior under `service/` and `app/`.

Obtaining a reference identifies the device. Exclusive acquisition checks its
state at runtime and can return `Busy`; Rust's type rules then govern the acquired
handle. Battery instead protects each status query. These guarantees apply to
the configured objects, with limits for public construction and direct native
access. See the [ownership contract](../docs/static-device-composition.md#permanent-device-objects-and-temporary-sessions)
and [NuttX path comparison](../docs/nuttx-device-access.md#paths-and-device-ownership).

To migrate existing callers, replace the `nxrs-composition` dependency with
`nxrs-device` and change `composition::` paths to `device::`; profile fields and
catalogue paths are unchanged.

```rust,ignore
let session = imu_service::ImuService::new()
    .start_on(device::imu::primary_imu(), sink)?;
```

For named LED access, enable the `nxrs-device` crate's `led` feature and declare
`nxrs-led` as a direct application dependency for the HAL traits:

```rust,ignore
use led::{Device, Led};

let mut leds = device::led::primary_led().open()?;
leds.set(0, true)?;
```

LED access refers to the HAL's existing object, so named access and `led::open()`
share one owner. The [profile guide](../website/guide/profiles.md#named-led-access)
shows how to add an alias for the one configured LED set.

Named display access uses the `display` feature and a direct `nxrs-display`
dependency for its `Device` and `Display` traits.
`device::display::primary_display().open()` acquires the same display as
`display::open()`. The [display profile example](../website/guide/profiles.md#named-display-access)
shows its required endpoint setting and aliases for the one configured panel.

Named touch access uses the `touch` feature and a direct `nxrs-touch` dependency
for its `Device` and `Session` traits.
`device::touch::primary_touch().open(sink)` shares acquisition with
`touch::open(sink)`. Other opens stay `Busy` until the worker has retired its
sink and descriptor. Dropping the session requests cancellation; `join()` waits
for cleanup. See the [touch profile example](../website/guide/profiles.md#named-touch-access)
for its required endpoint and aliases.

Named microphone access uses the `audio` feature and a direct `nxrs-audio`
dependency for its `Device`, `Capture` and `Stream` traits.
`device::audio::primary_audio().open()` and `.stream(stack_bytes)` share admission
with the default audio functions. Streaming acquires inside its worker and
reports startup errors through the stream. The [audio guide](../hal/audio/README.md)
describes aliases, slot selection and retained ownership after failed cleanup.

Named camera access uses the `camera` feature and a direct `nxrs-camera`
dependency for its `Device` and `Camera` traits.
`device::camera::primary_camera().open()` and `camera::open()` share ownership.
Stopping capture retains the handle's reservation for another start. Dropping
the handle releases ownership after safe cleanup; if DMA cannot be stopped,
ownership and buffers remain reserved until reboot. The
[camera profile example](../website/guide/profiles.md#named-camera-access)
shows its endpoint and aliases.

## Register a driver

To add a sensor on a supported bus, export its driver type and declare the
compatible and bus in the driver's `bindings.toml`. Set its capability in
`package.metadata.nxrs.device`. Register the driver once as a renamed optional
path dependency in the composition crate's NuttX dependency table. Cargo uses that alias as
the driver's feature. Then select the sensor and its resources in the board
profile.

```toml
[target.'cfg(target_os = "nuttx")'.dependencies]
sensor = { package = "nxrs-sensor", path = "../driver/sensor", optional = true }
```

The exported type takes the bus adapter as its first type parameter. IMU drivers
that store a delay provider declare `stores-delay = true` in their device
metadata and take the delay type as a second parameter. The build generates the
typed constructor reference. Each HAL owns acquisition, lifecycle and cleanup.

Mock and simulation devices come from their HALs. With no profile, the primary
accessors return unavailable devices. Use the `imu` and `probe` features and
`device::probe` for physical IMU diagnostics. Drivers that support the
sensor-reference diagnostic declare `sensor-reference = true` and export
`enable_sensor_reference`.

Diagnostic product builds select the catalogue's existing `probe` feature. Its
weak IMU/GNSS forwards instrument only capabilities already selected by Cargo;
enabling `probe` alone does not acquire an otherwise unused device capability.

## Select resource dependencies

The capability feature enables the portable HAL and shared construction support.
Separate additive features enable the concrete bus adapters. This catalogue
declares the mapping in its own metadata:

```toml
[package.metadata.nxrs]
device-capabilities = ["imu", "gnss", "battery", "led", "display", "touch", "audio", "camera"]
resource-features = { i2c = "i2c", spi = "spi" }

[features]
i2c = ["dep:nxrs-i2c"]
spi = ["dep:nxrs-spi"]
```

The values must name ordinary features declared by that catalogue. A product
catalogue can use different feature names or group several dependency edges in
one feature. The frontend derives the union required by devices of consumed
capabilities and asks Cargo to enable it alongside the driver features. An
I2C-only IMU configuration therefore excludes the SPI adapter and native helper;
a mixed I2C/SPI configuration selects both. Native preparation consumes Cargo's
resolved graph. These graph guarantees do not by themselves measure final
firmware size.

## Own the catalogue in an external product

A product can keep its composition and drivers outside the NXRS checkout. Select
the composition package relative to the product's Cargo workspace root:

```toml
[workspace.metadata.nxrs]
device-catalogue = "composition"

[workspace.dependencies]
sensor = { package = "product-sensor", path = "drivers/sensor" }
```

The composition member declares its capabilities and imports the driver through
the ordinary optional dependency edge:

```toml
[package.metadata.nxrs]
device-capabilities = ["imu"]
resource-features = { i2c = "sensor-bus" }

[features]
imu = ["dep:nxrs-imu"]
sensor-bus = ["dep:nxrs-i2c"]

[target.'cfg(target_os = "nuttx")'.dependencies]
sensor = { workspace = true, optional = true }
```

These excerpts show the registration fields; the composition package still owns
its checked-in typed factory, resource construction, generic preparation adapter
and normal Rust dependencies. The driver owns its `device` metadata and binding
files. No SDK chip registry or generator model branch is needed. The product
application declares the composition as a direct dependency, with the portable
capability feature enabled; renaming and workspace inheritance are supported.

The product build checks construction-module use in its selected local production
packages. Only HAL capability packages and a catalogue matching the resolved
profile may use that API. Applications and services use the named accessors;
adding catalogue metadata to a consumer does not bypass the check. Catalogue
factories must still create owners only from the prepared declarations and keep
aliases on the same object. The check does not inspect macro-generated consumer
code or prevent native code from opening the same endpoint.

From the NXRS checkout, use the same build frontend with the external application
manifest:

```sh
cargo nxrs --workspace-root /path/to/nxrs build \
  --manifest-path /path/to/product/app/Cargo.toml --profile product-board
```

The SDK root supplies profiles, BSP contracts and pinned native inputs. If the
product workspace has no catalogue selector, the SDK catalogue remains the
default. A product catalogue replaces only the capabilities it declares; the
SDK continues to supply the others. Cargo normalizes inherited dependency paths
and aliases. The product
workspace manifest, catalogue manifest, driver manifests and binding bytes enter
the receipt and generated-input freshness checks; changing the selector or an
inherited path requires a fresh build preparation.

Catalogue discovery currently reads local path sources, including inherited
workspace path dependencies. Ordinary Git and registry dependencies remain valid
Cargo declarations, but their binding files are not discovered. A requested
device must have a discoverable binding; explicit binding imports from unsupported
sources fail with a source diagnostic. Discovery does not trigger an all-features
dependency fetch. A remote catalogue publication contract needs a future
integration with Cargo's resolved package locations.
