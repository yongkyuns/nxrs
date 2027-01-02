# Configure and build

To run the same application on a different board, choose an application and target, such as `cargo nxrs build motion_tracker-cores3`. NXRS resolves the profile that supplies the board, drivers and named devices. Apply an overlay when you need a variation of an existing profile, such as a different device address or pin assignment.

Run the commands from the NXRS checkout unless a step specifies an application directory. Profile inspection uses the host build tool. Use the configuration prerequisites below and the [target tool setup](firmware.md#prepare-ubuntu) when building ESP32-S3 firmware. Start by [inspecting a profile](#inspect-a-profile-before-changing-it). To edit a native setting, follow [Configure NuttX](configure-nuttx.md). The [firmware walkthrough](firmware.md) uses the same selection process in QEMU.

The [platform guide](status.md) introduces the boards and their available hardware before you choose a target.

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

<span id="configuration-responsibilities"></span>

The [composition and build model](composition.md) explains which inputs supply the configuration and how they select implementations.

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

The [second-device example](device-configuration.md#add-a-second-sensor-on-cores3) contains a complete overlay plus matching inspection, build, and board checks. When adapting it, keep the same overlay arguments on the inspection and real build commands. An overlay can select an implemented device; it cannot add the driver, BSP registration, or electrical support for a new part.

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

<span id="configure-nuttx"></span>
<span id="edit-a-profile-or-overlay"></span>
<span id="resource-mutex-defaults"></span>
<span id="where-settings-are-saved"></span>
<span id="check-build-and-recover"></span>

Use the [configuration editor guide](configure-nuttx.md) to inspect and edit effective native settings and profile fields.

<span id="build-workflow-build-workflow"></span>
<span id="build-workflow"></span>
<span id="build-workflow-choose-the-right-command"></span>
<span id="build-workflow-know-which-input-owns-a-decision"></span>
<span id="build-workflow-next-steps"></span>

## Build and inspect firmware

Build with the selected profile and overlays. The frontend prepares and validates native and Rust inputs, compiles the chosen application and records the resulting artifacts.

<span id="follow-a-nuttx-build"></span>

<span id="build-workflow-follow-a-nuttx-build"></span>

For the relationship between Cargo, native configuration and linking, see [Device composition and builds](composition.md#follow-a-nuttx-build).

<span id="build-workflow-inspect-before-compiling"></span>

### Inspect before compiling

From the tutorial application directory, inspect its profile and build plan.

```sh
cargo nxrs profile --platform esp32s3-qemu-mock
cargo nxrs build --target esp32s3_qemu_mock --dry-run
```

The first command prints the resolved profile, including source paths and any composition information. The second prints the selected binary, shell command, backend, output directory, and deployment inputs. For the first tutorial application, the default output is `target/build/hello-esp32s3_qemu_mock/` inside that application.

A dry run catches selection and profile errors without compiling. Its dependency resolution remains `pending`; driver, resource, and model feature requests are not yet a completed Cargo result. It does not resolve native Kconfig, check that the target compiler is installed, prove that an image links, or verify attached hardware. Use `cargo nxrs config check` with the same application/profile selections to check effective native settings before the real build and target execution.

Use `cargo nxrs config --help` for native editing and inspection, and `cargo nxrs build --help` for build switches. [Configure NuttX](configure-nuttx.md) explains prerequisites, the editing cycle, and where settings are saved. Persistent product settings belong in the profile and its overlays; inspection and subsequent builds consume those same inputs. Diagnostic Kconfig and ABI command-line overrides remain qualification tools.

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

<span id="device-instances"></span>
<span id="named-led-access"></span>
<span id="named-audio-access"></span>
<span id="named-display-access"></span>
<span id="named-touch-access"></span>
<span id="named-camera-access"></span>
<span id="required-and-optional-devices"></span>

Use [Configure devices](device-configuration.md) to add named devices and select the required or optional capability bindings.

## Portable development with Cargo

For host code using profile-selected HALs, `NXRS_PLATFORM` selects the profile. For example, in Bash or Zsh, check the LED HAL with the Linux host binding:

```sh
NXRS_PLATFORM=linux cargo check -p led
```

Use the host’s profile name, such as `macos` or `windows`, and follow the [environment-variable syntax for your shell](getting-started.md#set-environment-variables).

NuttX firmware and qualification builds use `cargo nxrs build`; their Cargo adapters require its prepared inputs. For host fixtures, use the profile matching the host and package, with the prerequisites in the owning HAL's documentation. Standard-library-only programs, including the first examples, do not need a profile. Without one, HAL crates expose portable contracts and leave hardware implementations unbound.

<span id="add-a-nuttx-board"></span>
<span id="prepare-the-nuttx-bsp"></span>
<span id="connect-the-bsp-to-nxrs"></span>

See [Add a NuttX board](add-board.md) for native BSP bring-up and resource registration.

## Check a configuration change

Keep the application source unchanged while you inspect and build the new profile. On the target, check that NuttX registered the expected resources, then open the capability and exercise useful I/O. Test cleanup and reopening as well as the first successful operation.

Record the source revision, profile, overlay order, image, and observed hardware behavior. This separates a successfully resolved configuration from a working device. Continue with [Testing and debugging](testing.md) for the verification steps.
