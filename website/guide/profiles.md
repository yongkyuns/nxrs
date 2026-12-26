# Profiles and overlays

To run the same application on a different board, choose an application and target, such as `cargo nxrs build motion_tracker-cores3`. NXRS resolves the profile that supplies the board, drivers and named devices. Apply an overlay when you need a variation of an existing profile, such as a different device address or pin assignment.

Start by [inspecting a profile](#inspect-a-profile-before-changing-it). To edit a native NuttX setting, go to [Configure NuttX](#configure-nuttx). The [firmware walkthrough](firmware.md) uses the same selection process in QEMU.

## Application and target are separate inputs

An application is a Cargo package. A target identifies the board or host OS. NXRS resolves the active configuration automatically. For a particular qualification build, this command plans an ESP32-S3 QEMU build of the standard-library demo.

```sh
cargo nxrs build std_demo-esp32s3_qemu_mock --dry-run
```

The same application can be built with a different profile without adding board branches to its `main()` function.

`cargo nxrs targets` lists app-target build targets. Use `cargo nxrs build event_demo-cores3` or `cargo nxrs build --app event-demo --target cores3`. An application can select a different target configuration in its `targets.toml`. Use a named qualification target such as `std_demo-esp32s3_qemu_mock` when testing a particular configuration. `cargo nxrs targets --all` lists these additional targets.

| Selection | Meaning | Where to find it |
| --- | --- | --- |
| Platform family | A supported host or board family with a default configuration | `platform/<family>/profile.toml` |
| Named product profile | A specific board/product configuration, optionally inheriting another profile | `platform/<family>/profiles/` |
| Qualification profile | A deliberate input for a particular test or emulator setup | `tests/profiles/` |
| Overlay | An ordered addition to profile settings or device composition | A TOML overlay selected by the profile or command |

An NXRS profile selects platform inputs; it is unrelated to Cargo's `dev` and `release` optimization profiles. A name ending in `mock` describes the selected test inputs, not the implementation of every dependency in the image.

## Configuration responsibilities

| Input | Owns |
| --- | --- |
| Cargo manifest | Packages, dependencies, and optional features |
| Application firmware metadata | Binary, NuttX command, entry priority, and stack |
| Native board `defconfig` | Shared board-wide NuttX defaults, validated before product settings |
| Platform profile | OS, board, devices, resources, implementation bindings, and product feature requests |
| Overlay | An ordered change to a base profile |
| Profile or overlay values | `[kconfig.values]` requests explicit native settings checked by NuttX |
| Profile or overlay requirements | `[kconfig.require]` asserts values in the effective native configuration |
| NuttX BSP and Kconfig | Native pin/controller configuration and device registration |

A reusable driver implements a device protocol. The profile selects its physical instance and resource bindings. A service receives the resulting capability, while the application chooses how that service participates in the firmware.

Follow the [I²C to SPI tutorial](sensor-bus.md) to inspect the concrete Rust types
generated for the same sensor and exercise both implementations in QEMU. The
tutorial also shows how to replace the sensor model and exercise all four sensor
and bus combinations in QEMU or the browser.

<figure class="architecture-art">
  <img class="theme-light" src="../../docs/assets/nxrs-profile-composition.svg" alt="Profiles and ordered overlays resolve resources, physical devices, and logical aliases into native configuration and typed Rust access.">
  <img class="theme-dark" src="../../docs/assets/nxrs-profile-composition-dark.svg" alt="Profiles and ordered overlays resolve resources, physical devices, and logical aliases into native configuration and typed Rust access.">
  <figcaption>One resolved configuration connects native resource registration and Rust device construction. Application behavior remains in source code. <a href="../../docs/assets/nxrs-profile-composition.svg">Open SVG</a>.</figcaption>
</figure>

The composition schema is implemented for the device families listed in the [composition reference](../../docs/peripheral-composition.md). It is not a universal declaration language for every HAL. Some capabilities use native operating-system facilities directly and do not need a chip catalogue or resource wrapper.

## Find supported settings

The [profile settings reference](../../docs/profile-settings.md) lists common
keys, types, defaults and native resource choices. A name under `resources` or
`devices` is chosen by the product. Its record contains common keys such as
`binding`, `frequency` and `compatible`.

Discover the available options for your board, then inspect a single field.
The second command returns the resource bindings supported by CoreS3.

```sh
cargo nxrs profile discover --platform cores3
cargo nxrs profile discover --platform cores3 --field resources.sensor_bus.binding
```

The discovery report includes HAL providers, supported device and bus combinations,
and the BSP's pin settings. Pass `--manifest-path` for a product-owned device
catalogue and repeat the same `--overlay` selections as your build.

In Zed or VS Code, use a TOML language server that supports JSON Schema, such as
[Tombi](https://tombi-toml.github.io/tombi/) or [Taplo](https://taplo.tamasfe.dev/).
The repository's schema associations provide completion, field descriptions and
validation for profiles and overlays. The common schemas include the SDK's
available hardware choices. To narrow the choices to a selected board or
external product, export a contextual schema beside the TOML file:

```sh
cargo nxrs profile schema --platform cores3 --overlay-schema > local-overlay.schema.json
```

Put `#:schema ./local-overlay.schema.json` at the top of an overlay when the
schema is in the same directory. Use `--manifest-path` if the product uses its
own catalogue. Omit `--overlay-schema` for a full profile. Regenerate the file
when its selected board or catalogue changes. The schema checks authored values,
while the normal resolver checks inherited values, shared hardware claims and
native settings. In `cargo nxrs config`, the profile inspector also shows field
help and permitted values.

## Inspect a profile before changing it

Find which board, device, and resource settings the builder will use before
you edit a file or compile. Run the same profile and overlay selection here
that you plan to build.

```sh
cargo nxrs platforms
cargo nxrs profile --platform esp32s3-qemu-mock
cargo nxrs build std_demo-esp32s3_qemu_mock --dry-run
```

The default configurations are under [the platform directories](../../platform/). Use [tests/profiles](../../tests/profiles/) to find a specific test or qualification input.

The resolver validates device/resource bindings and records the resolved configuration with the build. Checked BSP mappings under `platform/nuttx/resources/` connect admitted native settings to Rust endpoints.

Use `hardware.hal` to see the selected provider for each capability and the
driver implementation for each composed device. For example,
`cargo nxrs profile --platform m5stack-cores3-display` shows `nuttx` as the
display provider. Set `[hal]` to choose the provider. Set a device's `compatible`
and `bus` in the profile or an overlay to choose its driver binding and resource.
`setting-sources` identifies the files that supplied those values.

The `hardware` section groups declared devices under their controller paths.
It covers composed devices and named NuttX endpoints.
Each controller lists its resource IDs and available BSP binding and pin settings,
with device addresses or chip selects and aliases underneath. Wake and PPS
references point to the separate `signals` entries. Named native endpoints appear
as leaves because their underlying bus connections are not described by the
composition. Their profiles can be inspected without a composition header.

Its `scope: "declared"` includes board devices the application may not use. The
report describes the validated configuration; it is not a runtime device tree or
proof that a device is present or linked into the firmware. The same view appears
under `deployment.hardware` in build reports, including dry runs. It is built on
the host and adds no runtime registry.

After a NuttX build, `provider-selection.json` lists the exact sources under
`native-resources[].sources`. A HAL that needs a private native adapter selects
it from the configured board or chip. The source path shows the variant that was
compiled. See the [HAL implementation boundaries](../../docs/hal-platform-architecture.md#required-implementation-boundaries).

The report's `setting-sources` shows where each profile field was written.
`build-policy` shows the selected NuttX build options and why they were selected;
`resource-budgets` shows native application entry stack sizes and priorities.
Rust worker stacks are owned by the components that create them and measured in
target diagnostics. Use `--dry-run`
with the actual build flags to include command settings and startup overrides.
`config show` also includes the resulting native stack settings. Runtime tests
are still needed to measure actual stack use and workers configured in code.

Unknown top-level profile fields and unknown or mistyped `[build]` and Kconfig
settings fail early. Product annotations belong in `[metadata]`. Most
top-level tables, including `[build]`, replace the corresponding inherited
table. Native settings, devices and resource records follow the merge rules below.

Read the output in this order:

1. Check the profile name, target, and board. Make sure this is the configuration you intend to build.
2. Check capability bindings. Availability here does not prove the application actually depends on that capability.
3. Follow the device's controller and aliases in `hardware`, then check its resource settings and any wake or PPS signal references.
4. Check the source list and setting sources to see which profile or overlay supplied the final value.
5. Use `cargo nxrs config check` with the same application and profile selections to check native Kconfig resolution. After a real NuttX build, inspect the effective `resolved.config` retained with the image.

Profile inspection uses `--platform` even when the argument is an explicit profile name. Use `cargo nxrs profile --help` for profile inspection, `cargo nxrs config --help` for native settings, and `cargo nxrs build --help` for builds. A dry run validates selection; native resolution, compilation, and physical acquisition are separate checks.

## Apply an overlay

Keep the working profile as a starting point when only a device or setting
needs to change. An overlay records that difference as a separate input you
can inspect alongside the base.

A TOML overlay can change devices, resources, or aliases in a base composition.
It can also add profile settings. `[kconfig.values]` selects native settings,
`[hal]` can bind a capability the base leaves unbound, and `[console]` can set
the console device. These settings do not require a composition. Use
`--overlay` or the profile's `overlays` list. Run `cargo nxrs config check` with the same overlay arguments
to validate the effective Kconfig.

Resolution applies inherited profile values, the child profile, declared overlays from ancestor to child, and finally command-line overlays in their supplied order. Declared overlay paths are relative to the declaring profile; command-line overlay paths are relative to the selected NXRS root.

| Change | Merge behavior |
| --- | --- |
| Select explicit native values | `[kconfig.values]` merges by symbol; later requests take precedence |
| Assert the effective value of a native symbol | `[kconfig.require]` merges by symbol; later assertions take precedence |
| Bind a capability left unbound by the base | Add its `[hal]` binding; an overlay cannot replace an existing binding |
| Set the console device | Supply the complete `[console]` table; it replaces the inherited table |
| Select optional Cargo features | `[cargo.features]` merges by feature name; `[cargo] default-features` replaces the inherited value |
| Update a named resource or device | Merge the supplied properties; later scalar and array values replace earlier values |
| Change a device's `compatible` or a resource's `binding` | Replace the whole record and supply its required fields again |
| Change `wake` or a resource's `kconfig` | Replace that table as a unit |
| Change an alias | Replace the named assignment |
| Remove a device, resource, or alias | Use the explicit removal list and repair references that would become invalid |

Overlays cannot change the execution OS, target, BSP, or composition mode, and
cannot include further overlays. A TOML overlay can use `[kconfig.values]`
or `[kconfig.require]`. Use `"default"` in either table to release an inherited
entry. Use a named profile to replace an existing HAL binding. The resolver checks the final
graph for missing references, unsupported combinations, duplicate physical
claims, and conflicting declared native settings.

For example, two revisions of an IoT device may use different supported peripheral parts while keeping the same application-level capability. Their profiles describe that difference. The application should not need to inspect a board name to choose its behavior.

The [second-device example](examples.md#add-a-second-sensor-on-cores3) contains a complete overlay plus matching inspection, build, and board checks. When adapting it, keep the same overlay arguments on the inspection and real build commands. An overlay can select an implemented device; it cannot add the driver, BSP registration, or electrical support for a new part.

### Select optional software features

Use the profile or an overlay to enable an existing Cargo feature for a product
variant. The Motion Tracker probe overlay, for example, enables the application's
capture and messaging instrumentation hooks without changing native settings.

```toml
[cargo.features]
probe = true
```

```sh
cargo nxrs config motion_tracker-cores3 \
  --overlay tests/profiles/motion-tracker-probe.overlay.toml
```

Set a feature to `false` in a later overlay to remove an earlier profile
request. Feature names can include a direct dependency alias, such as
`"dependency/feature"`. Under `[cargo]`, `default-features = false` disables
the application's Cargo defaults. Required dependency features and features
derived from hardware bindings still follow their Cargo and profile contracts.
Use the same selection when building the product.

## Configure NuttX

Use `cargo nxrs config` to edit the native settings for the application and profile you intend to build. Run it from the NXRS checkout with its pinned NuttX sources initialized.

On macOS, NXRS uses `python3` and downloads any missing pinned Kconfig tools to `target/nxrs-config` on first use. The cache works offline after the download. On other hosts, install the [NuttX host tools](https://nuttx.apache.org/docs/latest/quickstart/install.html) and `kconfiglib==14.1.0` in the Python environment used by `olddefconfig`.

**Save & sync also needs the target's compiler and SDK** to prepare build inputs. The [firmware setup](firmware.md#prepare-ubuntu) supplies these for the ESP32-S3 tutorial.

```sh
cargo nxrs config event_demo-cores3
```

With no arguments, the terminal command offers application and NuttX target choices. From inside `app/<name>/`, it infers the application. Use the same `--manifest-path`, `--target`, and ordered `--overlay` arguments as your build for an external application or product variant. `cargo nxrs config --help` lists selections and examples.

Press **F3** to browse NuttX product profiles in the editor. Type a profile or board name to filter the list, then use ↑ and ↓ and press Enter to open a profile for the current application. The editor keeps your command-line overlays and checks that the selected profile works with them. If you have unsaved edits, you can cancel and save them first. A failed switch leaves the current profile and draft open.

Save & sync uses the selected profile's usual output directory under `target/build`. An explicit `--out` applies to the profile selected at launch.

1. **Find a setting.** The editor opens at the top of the NuttX menu with the prompts available in the current configuration. The table aligns setting names, effective values, and status. Group rows open another menu. Use ↑ and ↓ to move, Enter or → to open a group, and ← to go up. Press `z` to show unavailable prompts. Use `g` to jump to a group, or `/` to search globally by prompt or native symbol, such as `CONFIG_DEBUG_ASSERTIONS`. Escape returns to the menu you were browsing. On a setting, press Enter to read its details and see the exact symbol name.
2. **Understand its state.** The summary shows the effective value and any restriction on editing. Press `p` for the relationship map. Its arrows show condition inputs, incoming and outgoing `select` and `imply` rules, and settings that reference this setting in their conditions. Use Enter to follow a link and Escape to return. Press `t` for the exact native expressions, defaults, and source locations.
3. **Make an edit.** Press Space to change the value. NuttX evaluates dependencies and permitted values; a requested value that cannot take effect appears as a problem. Edited settings are marked in the list. Press `c` to toggle the Changed filter for settings requested in the current draft.
4. **Review and save.** Press `r` or uppercase `S` to review. Blocking problems appear first. The bar chart counts effective value changes by top-level NuttX group after resolution. A setting with several locations counts once. Check the destination files and before-and-after values, then press `S` in Review to save and sync. After success, the saved configuration becomes the new baseline for later edits.

**Location** shows where NuttX organizes a setting. **Requires** shows the condition that restricts it. **Enabled by** lists other settings currently selecting its value. A link in the map can be conditional, including alternatives and negated inputs. Use the chart and value changes in Review to see what actually changed in the draft. **Owned by** identifies read-only values supplied by build requirements or resources. Supported I2C and UART pin edits update their owning resource field in the profile or overlay.

Tab switches between Settings and Detail; the active pane is emphasized. Escape closes a popup, returns from a detail or prerequisite, or clears a list filter. It never quits the editor. Use `d` to remove an ordinary native override; for a resource pin, it discards that pin's unsaved edit. Press `q` or Ctrl-C to quit; unsaved edits require confirmation before being discarded. Previously saved edits remain.

The Changed view tracks your draft requests. Pending values appear immediately while NuttX resolves the latest draft in the background. You can navigate and edit settings that were available in the last resolved configuration. Newly enabled settings become editable when their native conditions resolve. Review may show additional effective changes. Save & sync becomes available after the latest draft resolves.

In a terminal that reports mouse input, click the toolbar, a group or setting, a profile layer, or a row in a picker. Use the wheel over a list to move its selection, or over details and Review to scroll. Click a setting to view it, then press Space to edit. The activity indicator names the current background task and clears when it finishes. Set `NO_COLOR=1` to use text and emphasis without syntax colors.

### Edit a profile or overlay

Press **F2** to list the TOML profile and overlay files in the order NXRS applies them. Open a layer, then choose a section. Each section groups fields under one top-level TOML key. **General** holds fields that are outside a table. The settings table aligns names and values, and the inspector shows the selected field's full value, source, and edit status. Use Tab to focus and scroll the inspector. Space edits an existing value or list entry using TOML syntax. Review shows the file that will change. An inherited file may be shared by other profiles. Session selectors such as `extends` and `overlays` are read-only in this view.

Press **/** to search all loaded layers or **f** to filter one layer. Match field names, values, source paths, or direct `CONFIG_*` symbols. Results update as you type. Enter keeps the results so you can edit a match. Escape cancels typing or clears the results. The selected result shows its source file.

Fields that directly name a native symbol show its `CONFIG_*` name. After editing a field, press **i** to compare the current draft with the same draft without that edit. A later overlay can override the field, and settings used only by the Rust build can leave the Kconfig values unchanged. Use **d** to discard an individual field edit. Review shows the combined effects of the full draft. Press F2 to return to the native menu.

Press **F4** to inspect the resolved configuration, including inherited profile
values, HAL bindings, build and resource budgets, and Cargo's selected production
packages and effective features. Open a section or search with `/`. The worker
resolves Cargo on demand using the selected target compiler. If the SDK is
unavailable, the view shows the feature requests and explains why component
resolution is pending. F2 opens the authored settings for editing. The NuttX
menu continues to show effective native settings. `cargo nxrs config show`
provides the same combined report as JSON.

### Resource mutex defaults

Normal NuttX builds enable kernel priority inheritance and select `INHERIT` for
default pthread mutexes, including the pinned implementation used by ordinary
`std::sync::Mutex`. These settings are owned by the build policy and stay
read-only in the editor. `CONFIG_SEM_PREALLOCHOLDERS=0` gives each resource mutex
an embedded holder record; it does not disable tracking. Notification and
counting semaphores keep the `NONE` protocol.

You can inspect the policy alongside the selected profile:

```sh
cargo nxrs config explain CONFIG_PTHREAD_MUTEX_DEFAULT_PRIO_INHERIT event_demo-cores3
cargo nxrs build event_demo-cores3 --dry-run
```

The dry-run report includes `mutex_policy`. A real build retains the effective
configuration and policy in `resolved.config` and `kconfig-requests.json`.
Conflicting `.conf`, overlay or raw Kconfig requests fail instead of changing
the normal policy.

Deliberate negative controls use `--qualification-mutex-policy no-inherit` or
`kernel-pi-disabled`, paired with `--qualification-mutex-reason`. They require a
package explicitly marked `qualification-only = true`; selecting a test profile
alone does not grant an exception. `no-inherit` selects `NONE` for default
pthread/std mutexes while native `nxmutex` locks retain kernel PI. Use the
[owner qualification workflow](../../tests/owner-qualification/README.md) for
the maintained mutex controls, and the
[build-system reference](../../docs/build-system.md#resource-mutex-policy) for
the exact settings and evidence. Priority inheritance helps a mutex holder run
when a higher-priority thread waits; lock ordering, bounded work and shutdown still need their
own design and qualification.

### Where settings are saved

The native board `defconfig` supplies the board defaults. When maintaining a
custom board, put shared hardware and native defaults in that file. NXRS checks
its authored values against the native board configuration before checking the
selected product. The configuration inspector shows the board setting and any
profile override. Additional product settings go directly into the profile or overlay:

```toml
[kconfig.values]
DEBUG_FEATURES = true
DEBUG_ASSERTIONS = true
RAMLOG_BUFSIZE = 4096
```

Use the symbol name without `CONFIG_`. A boolean maps to `y` or `n`, and an
integer maps to the native decimal literal. Use a string for other native
literals such as `"0x03"`, `"m"`, or `'"/dev/kmsg"'`. These explicit requests
must take effect in NuttX. Use `[kconfig.require]` to check an independently
derived value such as `ESP32S3_SPIRAM_SIZE = 8388608`. Mandatory build and
BSP settings remain checked by their owners.

The editor saves an ordinary change in the selected profile, or in the active
overlay that already supplies the setting. Review shows the exact destination.
Removing an override reveals the inherited value. Existing `.conf` inputs
remain supported for imported native fragments. NuttX still produces its own
`.config` during resolution.

### Check, build, and recover

Scripts use explicit selections and the same native resolution as the editor:

```sh
cargo nxrs config check event_demo-cores3
cargo nxrs config show event_demo-cores3
cargo nxrs config explain CONFIG_DEBUG_ASSERTIONS event_demo-cores3
cargo nxrs build event_demo-cores3
```

`check` reports configuration problems; `show` prints JSON; `explain` describes one setting's dependencies and ownership. The ordinary build consumes the saved profile, overlay, and resource inputs. Save & sync refreshes prepared inputs and any [Zed context](../../docs/editor-setup.md) already bound to that output directory; select that context once with `cargo nxrs editor --build-dir <path>`.

**Saved; sync failed** means the source edits are already present. Fix the reported compiler, SDK, or preparation problem, then press `S` again in review to retry. External source edits require reopening the selection before publishing another draft. If a source publication was interrupted, run `cargo nxrs config recover` before reopening. A save with no changes leaves sources and the existing build cache untouched.

## Device instances

Driver availability and physical instances are separate. Several instances can use the same driver, but each physical endpoint needs its own configured identity and ownership. The available acquisition API depends on the capability.

The [peripheral composition reference](../../docs/peripheral-composition.md) contains the schema and concrete device examples. The [static-device design](../../docs/static-device-composition.md) describes named devices and ownership. Keep those implementation details separate from the basic application/build workflow.

References and aliases point to configured objects. They do not independently acquire the hardware. The capability's acquisition method establishes an active lifetime and can report busy, unsupported, or initialization failure. Two aliases for the same physical device share ownership state; separate configured devices can have independent lifetimes while sharing a serialized bus.

Keep the logical alias stable when changing a supported chip or its board wiring.
The application can keep using the same capability API if the replacement meets
its requirements. These capability groups are not yet a complete physical device
tree. See [ownership checks](../../docs/static-device-composition.md#permanent-device-objects-and-temporary-sessions)
and [how devicetree enables reuse](../../docs/static-device-composition.md#portability-and-the-zephyr-comparison).

### Named LED access

Declare `nxrs-led` as a direct application dependency for the HAL traits, and
enable the `led` feature on the application's `nxrs-device` dependency.
For a NuttX profile, add an alias to the existing LED configuration:

```toml
[composition]
version = 1
mode = "hardware"

[hal]
led = "nuttx"

[led]
device = "/dev/userleds"

[aliases]
led_status = "led"
```

```rust,ignore
use led::{Device, Led};

let mut leds = device::led::status().open()?;
leds.set(0, true)?;
```

`status()`, `led()` and `primary_led()` refer to the same LED set, whose ID is
`led`. Their `open()` methods share ownership with `led::open()` and native
`UserLeds::open()`: while any handle is active, another open returns `Busy`.
Aliases name the whole set, not an individual LED index or another physical
endpoint. Only one LED set is currently supported. No bus or chip table is
required; omitting `[led]` keeps the `/dev/userleds` default. Existing profiles
without a composition header retain default accessors; configured aliases
require version 1 and the NuttX provider. Mock and unbound builds expose the
fixed default accessors.

### Named audio access

Enable `audio` on `nxrs-device` and depend directly on `nxrs-audio` for its
`Device`, `Capture` and `Stream` traits. `device::audio::primary_audio().open()`
and `.stream()` share the same microphone as the default audio
functions. Add `audio_<name> = "audio"` under `[aliases]` in a composition v1
profile to name that endpoint. The [audio guide](../../hal/audio/README.md)
shows the complete profile and explains slot selection, asynchronous stream
startup and ownership retained after failed cleanup.

### Named display access

Declare `nxrs-display` as a direct dependency for the HAL traits and enable the
`display` feature on `nxrs-device`. Add these fields to the board's NuttX
profile, using its registered display endpoint:

```toml
[composition]
version = 1
mode = "hardware"

[hal]
display = "nuttx"

[display]
device = "/dev/spi2"

[aliases]
display_panel = "display"
```

```rust,ignore
use display::{Device, Display};

let screen = device::display::panel().open()?;
let size = screen.size();
```

`panel()`, `display()` and `primary_display()` return the same device with ID
`display`. Their `open()` methods and `display::open()` share one owner; another
open returns `Busy` until the handle drops. The current provider supports one
panel on a dedicated SPI bus, and `[display].device` is required. The resolver
rejects a path also claimed by another native endpoint or resource. See the
[CoreS3 display setup](../../docs/m5stack-cores3.md#built-in-display) for its
panel and wiring requirements.

Profiles without a composition header retain `display()` and `primary_display()`;
aliases require version 1 and the NuttX binding. An unbound build exposes the
default accessors, whose `open()` returns `Unsupported`.

### Named touch access

Enable the `touch` feature on `nxrs-device` and declare `nxrs-touch` as a direct
dependency for the HAL traits. Add the registered touch endpoint and an alias
to the NuttX profile:

```toml
[composition]
version = 1
mode = "hardware"

[hal]
touch = "nuttx"

[touch]
device = "/dev/input0"

[aliases]
touch_front = "touch"
```

For example, receive one event and wait for the worker to finish:

```rust,ignore
use touch::{Device, Session};

let (events, received) = std::sync::mpsc::sync_channel(1);
let mut session = device::touch::front().open(move |event| {
    let _ = events.try_send(event);
    false
})?;
let first = received.recv()?;
session.join()?;
```

`front()`, `touch()` and `primary_touch()` return the same device with ID `touch`.
Obtaining that reference does no I/O. Opening it starts the existing touch
worker, sharing ownership with `touch::open(sink)`. The sink runs in task context
and must return promptly; returning false stops acquisition. Another open
returns `Busy` until the sink, descriptor and worker have retired, including
after the session is dropped. `join()` requests stop and waits for cleanup.

The current provider supports one touchscreen. `[touch].device` is required;
the resolver normalizes the path and rejects a conflicting resource or native
endpoint claim. Aliases require composition version 1 and the NuttX binding.
Profiles without that header retain `touch()` and `primary_touch()`. An unbound
build exposes those defaults, whose `open()` returns `Unsupported`.

### Named camera access

Declare `nxrs-camera` as a direct dependency for the HAL traits and enable the
`camera` feature on `nxrs-device`. Use the camera endpoint registered by the
board's NuttX profile:

```toml
[composition]
version = 1
mode = "hardware"

[hal]
camera = "nuttx"

[camera]
device = "/dev/video0"

[aliases]
camera_front = "camera"
```

```rust,ignore
use camera::Device;

let camera = device::camera::front().open()?;
```

`front()`, `camera()` and `primary_camera()` return the same device with ID
`camera`. Their `open()` methods and `camera::open()` share one owner. Another
open returns `Busy` while the handle exists, including after `Camera::stop()`;
the same handle can start capture again. Dropping it releases ownership after
safe cleanup. If DMA cannot be stopped safely, ownership and buffers stay
reserved until reboot. See the [camera HAL](../../hal/camera/README.md) for the
capture lifecycle.

The current provider supports one camera and requires `[camera].device`.
Composition v1 validates the endpoint and aliases, including conflicts with
other native endpoints and resources. Profiles without a composition header
retain `camera()` and `primary_camera()`; aliases require version 1 and the
NuttX binding. Mock and unbound builds expose the default accessors. Configured
mock access shares the open/drop ownership rule; explicit `MockCamera::new(...)`
fixtures and file replay remain independent. Unbound opens return `Unsupported`.

## Required and optional devices

Cargo enables the capability APIs the app uses. The profile determines which
implementations are available on the target. A missing optional binding leaves
the HAL unbound. Handle `Unsupported` when opening the device and continue
with the features the platform can provide. A device declared in the profile
can still fail to open if it is missing or fails to initialize.

For hardware the app requires, list the capability in its manifest.

```toml
[package.metadata.nxrs]
required-capabilities = ["camera"]
```

`cargo nxrs build` rejects a profile with a missing required binding before
compilation. A mock binding in a qualification profile can satisfy this
check. A successful build plan establishes that the declared capabilities are
available. Target linking, device acquisition and physical qualification are
separate checks. A capability requirement does not specify a device count,
sample rate or timing guarantee; an application that needs a secondary device
must also check that it is available.

Use the [application and profile examples](examples.md#application-and-profile-support)
to choose an existing configuration and see how a missing capability is reported.

## Portable development with Cargo

For host code using profile-selected HALs, `NXRS_PLATFORM` selects the profile. For example, check the storage package with the Linux host integration:

```sh
NXRS_PLATFORM=linux cargo check --locked -p nxrs-storage
```

On Windows, PowerShell uses an environment assignment before the command and removes it afterward:

```powershell
$env:NXRS_PLATFORM = "windows"
cargo check --locked -p nxrs-storage
Remove-Item Env:NXRS_PLATFORM
```

NuttX firmware and qualification builds use `cargo nxrs build`; their Cargo adapters require its prepared inputs. For host fixtures, use the profile matching the host and package, with the prerequisites in the owning HAL's documentation. Standard-library-only programs, including the first examples, do not need a profile. Without one, HAL crates expose portable contracts and leave hardware implementations unbound.

## Add a NuttX board

Start here if no existing profile covers your board. First establish that
NuttX can initialize the board and register the needed resources. Then describe
those existing resources to the NXRS builder so it can select them and construct
the Rust devices.

### Prepare the NuttX BSP

1. Start with the revisions of [NuttX](../../external/nuttx/) and
   [NuttX apps](../../external/nuttx-apps/) pinned by NXRS. For a
   supported board, inspect its schematic and existing defconfig for the
   console, flash and RAM layout, and the buses you need. For a new board on a
   supported SoC, add `boards/<arch>/<chip>/<board>/` with board headers,
   startup and bring-up sources, build rules, and
   `configs/<config>/defconfig`. Register the board in `boards/Kconfig`.
   A new SoC also needs a NuttX architecture or chip port.
   [NuttX board support](https://nuttx.apache.org/docs/13.1.0/components/boards.html)
2. In Kconfig, enable the controller, the required driver interface, and the
   board initialization hook that registers it. In the BSP, configure pin mux,
   power and reset as required by the hardware. Use the board's bring-up path
   to initialize controllers and register their endpoints before the app opens
   them. For example, `CONFIG_BOARD_LATE_INITIALIZE=y` enables
   `board_late_initialize()`, where NuttX can run setup that needs I/O or
   waits. [NuttX initialization hooks](https://nuttx.apache.org/docs/latest/reference/os/board.html)
3. Build a native NSH image first. In a clean, separate NuttX checkout with
   the board changes applied, the matching apps checkout at `../apps`, and
   the board's cross compiler, Kconfig and image tools installed, run the
   following with the actual board and configuration names. Use `-m` in
   place of `-l` on macOS. Enable the native resource settings in
   `make menuconfig` and use `make savedefconfig` to export defaults you
   want to keep in the BSP.

   ```sh
   ./tools/configure.sh -l -a ../apps BOARD:CONFIG
   make menuconfig
   make olddefconfig
   make
   ```

   Use the board's documented flashing procedure for the chosen bootloader
   and image layout. Boot to `nsh>`, check the expected nodes with `ls /dev`,
   and exercise the needed I/O. A visible node confirms registration. A
   transfer or sample checks the wiring and driver together.
   [NuttX build prerequisites](https://nuttx.apache.org/docs/latest/quickstart/install.html)

### Connect the BSP to NXRS

1. Put the BSP changes in a pinned revision, or add a
   [NuttX patch](../../upstream/nuttx/patches/) and register it in
   [upstream/build-patches.json](../../upstream/build-patches.json).
   The NXRS build extracts the pinned sources into its output directory
   before applying the registered patches.
2. Create `platform/<family>/profile.toml`. Give it a unique `name`, select
   `board = "<board>:<defconfig>"`, and set `target`, `crossdev`, `machine`,
   and `image`. Set the capability bindings in `hal` and native product settings in
   `[kconfig.values]`. Use the [configuration editor](#configure-nuttx) for explicit
   product settings. Use a checked-in profile for the same supported target as a
   reference. A new target or OS needs build support and the providers for the
   capabilities you intend to use.
3. For composed peripherals, add or extend
   `platform/nuttx/resources/<board>.toml`, using the board ID before the colon.
   Map each registered endpoint to the Kconfig requirements and native pin
   settings that produce it. Select those mappings and supply the actual
   wiring in the profile. See [Add a peripheral](hardware.md#add-a-peripheral).
4. Inspect the resolved profile with `cargo nxrs profile --platform <family>`.
   Run `cargo nxrs build <app-target> --dry-run`, then build
   without `--dry-run`. The build applies the profile to the board defconfig,
   runs NuttX Kconfig, and saves the effective settings in `resolved.config`
   in the build output. Boot the resulting image and verify the endpoints and
   application acquisition on the board.

For a variant within an existing family, add a named file under
`platform/<family>/profiles/` and set `extends` to the base profile's name.
Use an overlay for a wiring or device change you want to apply to an existing
profile. See the [CoreS3 profile](../../platform/cores3/profile.toml),
[its BSP mapping](../../platform/nuttx/resources/esp32s3-m5-cores3.toml), and the
[worked sensor example](examples.md#add-a-second-sensor-on-cores3).

## Check a configuration change

Keep the application source unchanged while you inspect and build the new profile. On the target, check that NuttX registered the expected resources, then open the capability and exercise useful I/O. Test cleanup and reopening as well as the first successful operation.

Record the source revision, profile, overlay order, image, and observed hardware behavior. This separates a successfully resolved configuration from a working device. Continue with [Testing and debugging](testing.md) for the verification steps.
