# Configure and build

To run the same application on a different board, choose an application and target, such as `cargo nxrs build motion_tracker-cores3`. NXRS resolves the profile that supplies the board, drivers and named devices. Apply an overlay when you need a variation of an existing profile, such as a different device address or pin assignment.

Run the commands from the NXRS checkout unless a step specifies an application directory. Profile inspection uses the host build tool. Use the configuration prerequisites below and the [target tool setup](firmware.md#prepare-ubuntu) when building ESP32-S3 firmware. Start by [inspecting a profile](#inspect-a-profile-before-changing-it). To edit a native NuttX setting, go to [Configure NuttX](#configure-nuttx). The [firmware walkthrough](firmware.md) uses the same selection process in QEMU.

## Application and target are separate inputs

A Cargo application supplies code and dependencies. A target selects the board or OS and its
default profile. An application can choose an existing alternative in `targets.toml`.
Qualification profiles are explicit.

```sh
cargo nxrs targets --all
cargo nxrs build event_demo-cores3
cargo nxrs build std_demo-esp32s3_qemu_mock --dry-run
```

| Input | Location |
| --- | --- |
| Platform default | `platform/<os>/profile.toml` or `platform/nuttx/<family>/<board>/profile.toml` |
| Product variant | Platform `profiles/` directory |
| Test configuration | `tests/profiles/` |
| Overlay | Ordered TOML change selected by profile or command |

The equivalent named build options are `--app event-demo --target cores3`. See [build
selection](../../docs/build-system.md).

## Configuration responsibilities

| Input | Owns |
| --- | --- |
| Cargo manifest | Packages, dependencies, and optional features |
| Application firmware metadata | Binary, NuttX command, entry priority, and stack |
| Native board `defconfig` | Shared board-wide NuttX defaults and native board identity |
| Platform profile | OS, board, devices, resources, implementation bindings, and product feature requests |
| Overlay | An ordered change to a base profile |
| Profile or overlay values | `[kconfig.values]` requests explicit native settings checked by NuttX |
| NuttX BSP and Kconfig | Native pin/controller configuration and device registration |

A reusable driver implements a device protocol. The profile selects its physical instance and resource bindings. A service receives the resulting capability, while the application chooses how that service participates in the firmware.

Follow the [I²C to SPI tutorial](sensor-bus.md) to inspect the concrete Rust types
generated for the same sensor and exercise both implementations in QEMU. The
tutorial also shows how to replace the sensor model and exercise all four sensor
and bus combinations in QEMU or the browser.

<figure class="architecture-art">
  <img src="../../docs/assets/nxrs-profile-composition.svg" alt="Profiles and ordered overlays resolve resources, physical devices, and logical aliases into native configuration and typed Rust access.">
  <figcaption>One resolved configuration connects native resource registration and Rust device construction. Application behavior remains in source code. <a href="../../docs/assets/nxrs-profile-composition.svg">Open SVG</a>.</figcaption>
</figure>

The composition schema is implemented for the device families listed in the [composition reference](../../docs/peripheral-composition.md). It is not a universal declaration language for every HAL. Some capabilities use native operating-system facilities directly and do not need a chip catalogue or resource wrapper.

## Find supported settings

The [profile settings reference](../../docs/profile-settings.md) describes keys, defaults and
resource bindings. Discover the choices for the selected board:

```sh
cargo nxrs profile discover --platform cores3
cargo nxrs profile discover --platform cores3 --field resources.sensor_bus.binding
```

Use the same `--manifest-path` and `--overlay` selections as your build. Zed or VS Code can use
the checked-in TOML JSON Schema associations. For board-specific completion, generate a
contextual overlay schema:

```sh
cargo nxrs profile schema --platform cores3 --overlay-schema > local-overlay.schema.json
```

Add `#:schema ./local-overlay.schema.json` to the overlay. Omit `--overlay-schema` for a full
profile. Regenerate after changing the board or catalogue. The resolver validates the complete
inherited configuration and physical claims.

## Inspect a profile before changing it

Run inspection with the same target and overlays that you will build.

```sh
cargo nxrs platforms
cargo nxrs profile --platform esp32s3-qemu-mock
cargo nxrs build std_demo-esp32s3_qemu_mock --dry-run
```

Read the result in this order:

1. Confirm the profile, target and board.
2. Check `hardware.hal` for selected providers and `hardware` for controllers, devices, aliases and wake signals.
3. Check `setting-sources` for the files supplying each value, `build-policy` for compiler and native choices, and `resource-budgets` for native entry stack and priority.
4. Run `cargo nxrs config check` with the same selections to validate native Kconfig. After a build, inspect `resolved.config` and the [build outputs](profiles.md#build-workflow-read-the-build-output).

The report describes declared configuration and its sources. Required hardware still needs target testing. Profile inspection uses `--platform` even with an explicit profile name. Default profiles live under [platform](../../platform/), test profiles under [tests/profiles](../../tests/profiles/).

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
| Bind a capability left unbound by the base | Add its `[hal]` binding; an overlay cannot replace an existing binding |
| Set the console device | Supply the complete `[console]` table; it replaces the inherited table |
| Select optional Cargo features | `[cargo.features]` merges by feature name; `[cargo] default-features` replaces the inherited value |
| Update a named resource or device | Merge the supplied properties; later scalar and array values replace earlier values |
| Change a device's `compatible` or a resource's `binding` | Replace the whole record and supply its required fields again |
| Change `wake` or a resource's `kconfig` | Replace that table as a unit |
| Change an alias | Replace the named assignment |
| Remove a device, resource, or alias | Use the explicit removal list and repair references that would become invalid |

Overlays cannot change the execution OS, target, BSP, or composition mode, and
cannot include further overlays. A TOML overlay can use `[kconfig.values]`.
Use `"default"` to release an inherited request. Use a named profile to replace an existing HAL binding. The resolver checks the final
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
cargo nxrs config motion_tracker-cores3 --overlay tests/profiles/motion-tracker-probe.overlay.toml
```

Set a feature to `false` in a later overlay to remove an earlier profile
request. Feature names can include a direct dependency alias, such as
`"dependency/feature"`. Under `[cargo]`, `default-features = false` disables
the application's Cargo defaults. Required dependency features and features
derived from hardware bindings still follow their Cargo and profile contracts.
Use the same selection when building the product.

## Configure NuttX

Use `cargo nxrs config` to edit the native settings for the application and profile you intend to build. Initialize the pinned NuttX sources in the SDK first. Run the command from your application directory, or select an application explicitly from the SDK checkout.

On macOS, NXRS uses `python3` and downloads any missing pinned Kconfig tools to `target/nxrs-config` on first use. The cache works offline after the download. On other hosts, install the [NuttX host tools](https://nuttx.apache.org/docs/latest/quickstart/install.html) and run `python3 -m pip install -c tools/build/nuttx/python-constraints.txt kconfiglib` in the Python environment used by `olddefconfig`.

**Save & sync also needs the target's compiler and SDK** to prepare build inputs. The [firmware setup](firmware.md#prepare-ubuntu) supplies these for the ESP32-S3 tutorial.

```sh
cargo nxrs config event_demo-cores3
```

With no arguments, the terminal command offers application and NuttX target choices. From an application directory, it infers the Cargo package. Use the same `--manifest-path`, `--target`, and ordered `--overlay` arguments as your build for an external application or product variant. `cargo nxrs config --help` lists selections and examples.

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

NuttX resources use the configured native mutex policy. Priority inheritance lets a higher-priority waiter donate priority to a lower-priority owner. Keep lock ordering, work under the lock and shutdown bounded. Use the [build policy reference](../../docs/build-system.md#resource-mutex-policy) for exact settings and qualification.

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
must take effect in NuttX. Kconfig derives values such as the SPIRAM size from
native hardware choices. Use `cargo nxrs config show` to inspect those values.
The build also checks mandatory settings owned by capabilities and BSP resources.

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

<span id="build-workflow-build-workflow"></span>
<span id="build-workflow"></span>
<span id="build-workflow-choose-the-right-command"></span>
<span id="build-workflow-know-which-input-owns-a-decision"></span>
<span id="build-workflow-next-steps"></span>

## Build and inspect firmware

Build with the selected profile and overlays. The frontend prepares and validates native and Rust inputs, compiles the chosen application and records the resulting artifacts.

<span id="build-workflow-follow-a-nuttx-build"></span>

### Follow a NuttX build

<figure class="architecture-art">
  <img src="../../docs/assets/nxrs-build-workflow.svg" alt="Application source, Cargo dependencies and a resolved profile feed target preparation, Cargo compilation, NuttX linking and artifact checks.">
  <figcaption>The build combines source and configuration into an image. The profile describes hardware and build inputs; the application still owns its runtime topology. <a href="../../docs/assets/nxrs-build-workflow.svg">Open SVG</a>.</figcaption>
</figure>

1. **Resolve the application and profile.** Read firmware metadata, profile inheritance, ordered overlays, supported bindings, and required capabilities. Validate target compatibility and resource conflicts.
2. **Prepare the target inputs.** Use the pinned native sources and [registered upstream patches](../../docs/upstream-patchsets.md#what-nxrs-changes). Configure NuttX and its generated headers, then select the matching Rust standard-library sources, compiler, and target settings.
3. **Resolve and compile the Cargo graph.** Cargo chooses dependencies and features. Shared preparation supplies validated device declarations and the consumed native helpers. Package adapters check those prepared inputs before using them.
4. **Link the firmware.** The Rust executable and configured NuttX build become the target image. Entry metadata registers the selected application command.
5. **Check and record the result.** Inspect the resulting configuration, ABI and source selection, symbols, image layout, and provenance. A successful build produces artifacts for the separate emulator or board execution step.

The frontend and its build-support dependencies run on your computer. The firmware runs the application and the code retained in the final link. Inspect the image when you need to account for that code.

<span id="build-workflow-inspect-before-compiling"></span>

### Inspect before compiling

From the tutorial application directory, inspect its profile and build plan.

```sh
cargo nxrs profile --platform esp32s3-qemu-mock
cargo nxrs build --target esp32s3_qemu_mock --dry-run
```

The first command prints the resolved profile, including source paths and any composition information. The second prints the selected binary, shell command, backend, output directory, and deployment inputs. For the first tutorial application, the default output is `target/build/hello-esp32s3_qemu_mock/` inside that application.

A dry run catches selection and profile errors without compiling. Its dependency resolution remains `pending`; driver, resource, and model feature requests are not yet a completed Cargo result. It does not resolve native Kconfig, check that the target compiler is installed, prove that an image links, or verify attached hardware. Use `cargo nxrs config check` with the same application/profile selections to check effective native settings before the real build and target execution.

Use `cargo nxrs config --help` for native editing and inspection, and `cargo nxrs build --help` for build switches. [Configure NuttX](profiles.md#configure-nuttx) explains prerequisites, the editing cycle, and where settings are saved. Persistent product settings belong in the profile and its overlays; inspection and subsequent builds consume those same inputs. Diagnostic Kconfig and ABI command-line overrides remain qualification tools.

<span id="build-workflow-read-the-build-output"></span>

### Read the build output

The default directory is `target/build/<app-target>/`. `--out` selects a different directory relative to the NXRS root. Keep separate output directories for concurrent builds.

| NuttX output | Use it to answer |
| --- | --- |
| `nuttx/nuttx` | Which linked ELF was produced? |
| `nuttx/<profile image name>` | Which image should the matching boot or flashing procedure load? |
| `resolved-profile.json` | Which profile inputs and resolved target configuration were handed to Cargo? |
| `resolved.config` | Which NuttX settings were effective after Kconfig resolution? |
| `provider-selection.json` | Which bindings, Cargo selections, and prepared resources were recorded? |
| `cargo-messages.jsonl` | Which compiler artifacts did Cargo report? |
| `std-source.json`, `abi-report.json` | Which standard-library source and ABI checks were used? |
| `nuttx-patches.json`, `nuttx-apps-patches.json`, `std-patch.json` | Which patches were applied to NuttX, NuttX Apps, Rust `std`, and `libc`? |
| `image-size.txt`, `image-layout.txt`, `provenance.txt` | What was linked, where was it placed, and which build inputs produced it? |

ESP32-S3 and signed MCUboot builds also record their applicable patches in `esp-hal-patches.json` and `mcuboot-patches.json`, respectively. For the scope and rationale of the patches, see [Upstream patchsets and provenance](../../docs/upstream-patchsets.md).

The image filename is profile-specific. The tutorial creates `nuttx.merged.bin` for ESP32-S3 QEMU; a different board or bootloader can require another image. Use the profile's board instructions instead of renaming an artifact.

Bindings listed in `provider-selection.json` are not by themselves a list of code retained in the image. A profile can make a capability available without your application consuming it. Use Cargo artifact records and final image inspection for dependency and footprint questions.

<span id="build-workflow-rebuild-after-a-change"></span>

### Rebuild after a change

Repeat the normal build command after editing source. Cargo and Make still run; they decide which compilation units need rebuilding. Compatible builds retain their compilation output, prepared native trees, and private SDK work. Generated files keep their timestamps when their contents do not change.

Profile, compiler, SDK, patch, or other configuration changes can invalidate retained state automatically. Each build regenerates its success evidence. A failed or interrupted rebuild does not leave a current successful qualification bundle behind.

Use `--clean` when you intentionally need a fresh build or the frontend requests it for inconsistent retained state:

```sh
cargo nxrs build --target esp32s3_qemu_mock --clean
```

Clean the selected output through the frontend. Its ownership checks protect unrelated directories. Do not edit generated native headers, resolved configuration, or prepared helper files as a way to configure the product; change the owning source or profile and rebuild.

<span id="build-workflow-keep-an-application-outside-the-sdk"></span>

### Keep an application outside the SDK

The first tutorial already uses an independent Cargo workspace. Its source, manifest, and lockfile belong to the application. The NXRS checkout supplies profiles, tool integration, and pinned native inputs.

Install the Cargo subcommand as described in [Getting started](getting-started.md#install-the-build-command), then run it from your application. It finds the nearest Cargo package and defaults to the SDK where it was installed. Use `NXRS_SDK_ROOT` to select another SDK, or `--workspace-root <path>` before the subcommand. From outside the SDK, relative build paths refer to your current directory. Inside the SDK or with the explicit root flag they refer to the SDK root. Use `--manifest-path` if you need to select another package.

As you add NXRS packages, declare normal Cargo dependencies using the actual package names and paths. Portable package checks can use Cargo directly. Selected NuttX builds use the frontend so their Cargo adapters receive a verified resolved profile and native preparation. Detached host consumers that need a profile provide `NXRS_SDK_ROOT` as described in the [external-consumer reference](../../docs/build-system.md#external-applications-and-package-boundaries).

A product workspace can select its own composition package with `workspace.metadata.nxrs.device-catalogue`. Declare that package as a direct application dependency with the capability features the application consumes. Run profile inspection and builds from the same application directory, or pass the same `--manifest-path` so both use that catalogue. Driver discovery supports local path packages, including workspace-inherited dependencies. See [product-owned catalogues](../../platform/device/README.md#own-the-catalogue-in-an-external-product) for the declarations and typed factory requirements.

<span id="build-workflow-optional-sdks-and-deployment"></span>

### Optional SDKs and deployment

Features that use the TLS or detector SDKs have explicit preparation commands:

```sh
cargo nxrs fetch tls
cargo nxrs fetch detector
```

Run them when the selected capability's guide calls for them. They prepare pinned sources for those integrations; neither is required by the introductory `hello` application. Ordinary Cargo dependency downloads and board-specific tool installation remain separate setup steps.

Signed product profiles require signing, verification-root, version, and security-counter inputs. Follow the [firmware update reference](../../docs/firmware-updates.md) for that lifecycle. Building and packaging produce artifacts; flashing, provisioning, and emulator execution are separate operations.

## Device instances

Driver availability and physical instances are separate. Several instances can use the same driver, but each physical endpoint needs its own configured identity and ownership. The available acquisition API depends on the capability.

The [peripheral composition reference](../../docs/peripheral-composition.md) contains the schema and concrete device examples. The [static-device design](../../docs/peripheral-composition.md#static-device-composition) describes named devices and ownership. Keep those implementation details separate from the basic application/build workflow.

References and aliases point to configured objects. They do not independently acquire the hardware. The capability's acquisition method establishes an active lifetime and can report busy, unsupported, or initialization failure. Two aliases for the same physical device share ownership state; separate configured devices can have independent lifetimes while sharing a serialized bus.

Keep the logical alias stable when changing a supported chip or its board wiring.
The application can keep using the same capability API if the replacement meets
its requirements. These capability groups are not yet a complete physical device
tree. See [ownership checks](../../docs/peripheral-composition.md#static-device-composition-permanent-device-objects-and-temporary-sessions)
and [how devicetree enables reuse](../../docs/peripheral-composition.md#static-device-composition-portability-and-the-zephyr-comparison).

### Named LED access

Declare `led` as a direct application dependency for the HAL traits, and
enable the `led` feature on the application's `device` dependency.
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

Enable `audio` on `device` and depend directly on `audio` for its
`Device`, `Capture` and `Stream` traits. `device::audio::primary_audio().open()`
and `.stream()` share the same microphone as the default audio
functions. Add `audio_<name> = "audio"` under `[aliases]` in a composition v1
profile to name that endpoint. The [audio guide](../../hal/audio/README.md)
shows the complete profile and explains slot selection, asynchronous stream
startup and ownership retained after failed cleanup.

### Named display access

Enable `display` on `device` and depend on `display` for capability traits. A NuttX profile selects its registered display endpoint and composition aliases. The [display HAL guide](../../hal/display/README.md) documents the complete profile, open and drawing contract.

### Named touch access

Enable `touch` on `device` and depend on `touch`. Configure the registered input endpoint and logical aliases in the profile. See the [touch HAL API](../../hal/touch/src/lib.rs) for acquisition, event handling and shutdown.

### Named camera access

Enable `camera` on `device` and depend on `camera`. Select a supported video endpoint and capture settings in the profile. The [camera HAL guide](../../hal/camera/README.md) covers named access, borrowed frames, configuration and cleanup.

## Required and optional devices

Cargo enables the capability APIs the app uses. The profile determines which
implementations are available on the target. A missing binding leaves the HAL
unbound. Handle `Unsupported` when opening the device according to application
policy. A device declared in the profile can still fail to open if it is missing
or fails to initialize.

For an optional build-time check that rejects profiles lacking a binding, list
the capability in the application manifest.

```toml
[package.metadata.nxrs]
required-capabilities = ["camera"]
```

`cargo nxrs build` rejects a profile with a missing required binding before
compilation. A mock binding in a qualification profile can satisfy this
check. Opening a physical device verifies that acquisition can start.

## Portable development with Cargo

For host code using profile-selected HALs, `NXRS_PLATFORM` selects the profile. For example, in Bash or Zsh, check the LED HAL with the Linux host binding:

```sh
NXRS_PLATFORM=linux cargo check -p led
```

Use the host’s profile name, such as `macos` or `windows`, and follow the [environment-variable syntax for your shell](getting-started.md#set-environment-variables).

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
3. Build a native NSH image first. Use a clean, separate NuttX checkout with
   the board changes applied, the matching apps checkout at `../apps`, and
   the board's cross compiler, Kconfig and image tools installed. In Bash,
   run the following with the actual board and configuration names. Use `-m` in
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
2. Create `platform/nuttx/<mcu-family>/<board>/profile.toml` for a new board.
   Give it a unique `name`, select
   `board = "<board>:<defconfig>"`, and set `target`, `crossdev`, `machine`,
   and `image`. Set the capability bindings in `hal` and native product settings in
   `[kconfig.values]`. Use the [configuration editor](#configure-nuttx) for explicit
   product settings. Use a checked-in profile for the same supported target as a
   reference. A new target or OS needs build support and the providers for the
   capabilities you intend to use.
3. For composed peripherals, add or extend
   `resources/<native-board-id>.toml` within the board directory, using the board ID before the colon.
   Map each registered endpoint to the Kconfig requirements and native pin
   settings that produce it. Select those mappings and supply the actual
   wiring in the profile. See [Add a peripheral](hardware.md#add-a-peripheral).
4. Inspect the resolved profile with `cargo nxrs profile --platform <board>`.
   Run `cargo nxrs build <app-target> --dry-run`, then build
   without `--dry-run`. The build applies the profile to the board defconfig,
   runs NuttX Kconfig, and saves the effective settings in `resolved.config`
   in the build output. Boot the resulting image and verify the endpoints and
   application acquisition on the board.

For a variant within an existing family, add a named file under
the platform directory’s `profiles/` and set `extends` to the base profile's name.
Use an overlay for a wiring or device change you want to apply to an existing
profile. See the [CoreS3 profile](../../platform/nuttx/esp32s3/cores3/profile.toml),
[its BSP mapping](../../platform/nuttx/esp32s3/cores3/resources/esp32s3-m5-cores3.toml), and the
[worked sensor example](examples.md#add-a-second-sensor-on-cores3).

## Check a configuration change

Keep the application source unchanged while you inspect and build the new profile. On the target, check that NuttX registered the expected resources, then open the capability and exercise useful I/O. Test cleanup and reopening as well as the first successful operation.

Record the source revision, profile, overlay order, image, and observed hardware behavior. This separates a successfully resolved configuration from a working device. Continue with [Testing and debugging](testing.md) for the verification steps.
