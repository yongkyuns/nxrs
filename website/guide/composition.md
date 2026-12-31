# Device composition and builds

The build selects a product configuration without changing portable application code. Cargo defines the software dependency graph. NXRS resolves the physical device bindings and the native configuration that makes those resources available.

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


## Device instances

The selected driver describes a reusable implementation. Each configured instance describes a physical endpoint, including its resource, device-specific settings and logical name. Several devices may use the same driver and share a serialized bus. Aliases refer to a configured instance so an application can keep its accessor when a supported chip or wiring changes.

The selected capability defines acquisition and ownership at runtime. See [Device identity and acquisition](hardware.md#device-identity-and-acquisition) for its lifecycle and [the composition reference](../../docs/peripheral-composition.md) for the schema, supported bindings and construction rules.

<span id="build-workflow-follow-a-nuttx-build"></span>

## Follow a NuttX build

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


The [configuration guide](profiles.md) covers selecting a target and applying overlays. [Configure devices](device-configuration.md) shows the supported accessors and a worked hardware integration.
