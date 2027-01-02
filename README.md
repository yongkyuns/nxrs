<h1 align="center">
  <img src="docs/assets/nxrs-logo.svg" alt="NXRS" width="280">
</h1>

<p align="center">
  <a href="https://github.com/yongkyuns/nxrs/actions/workflows/portable.yml"><img src="https://github.com/yongkyuns/nxrs/actions/workflows/portable.yml/badge.svg?branch=main" alt="Portable services CI"></a>
  <a href="https://github.com/yongkyuns/nxrs/actions/workflows/website.yml"><img src="https://github.com/yongkyuns/nxrs/actions/workflows/website.yml/badge.svg?branch=main" alt="Website build and deployment"></a>
  <a href="LICENSE"><img src="https://img.shields.io/badge/license-MIT-73B9E2" alt="MIT license"></a>
</p>

<p align="center">
  <a href="https://yongkyuns.github.io/nxrs/">Website</a> ·
  <a href="https://yongkyuns.github.io/nxrs/guide/getting-started/">Getting started</a> ·
  <a href="https://yongkyuns.github.io/nxrs/guide/overview/">Architecture</a> ·
  <a href="https://yongkyuns.github.io/nxrs/guide/examples/">Examples</a> ·
  <a href="https://yongkyuns.github.io/nxrs/api/">Rust API</a>
</p>

**NXRS is an independent, experimental development environment for portable Rust firmware.**

Develop embedded applications with Rust’s standard library and Cargo. Compose reusable services and hardware capabilities, select a target through declarative profiles, and test the application on your computer, in an emulator, or on physical hardware.

## Why this project?

- **Familiar Rust development.** Use familiar `std` APIs and Cargo to carry Rust development practices from a computer to firmware.
- **Portable applications.** Profiles and overlays select hardware resources and platform-specific implementations. Applications use typed capability interfaces.
- **Predictable execution.** Use explicit ownership, bounded storage and measured timing budgets. Event-driven messaging is available for independent workers.
- **Reusable test environments.** Exercise application behavior with host tests, device models and target firmware emulation.

Learn more in the [architecture overview](website/guide/overview.md) and [RTOS performance comparisons](website/guide/design-tradeoffs.md).

## Getting started

Install [Git, Rust and native build tools](website/guide/getting-started.md#install-the-host-tools) for Linux, macOS or Windows. Clone the SDK and run your first application with Cargo. The ESP32-S3 firmware walkthrough that follows uses Ubuntu 24.04 on x86-64.

```sh
git clone --depth 1 https://github.com/yongkyuns/nxrs.git
cd nxrs
```

Create an application in an unused sibling directory and run it with ordinary Cargo.

```sh
cargo new ../hello
cd ../hello
cargo run
```

Cargo prints `Hello, world!`. The [Getting started](website/guide/getting-started.md#create-a-source-project) explains the source package.

## Building firmware

For the ESP32-S3 QEMU walkthrough, return to the NXRS checkout on Ubuntu 24.04 x86-64. Install the subcommand and prepare the [target build tools](website/guide/firmware.md#prepare-ubuntu).

```sh
cd ../nxrs
cargo install --path tools/build --locked
```

Return to your application directory, list the targets, and build the image.

```sh
cd ../hello
cargo nxrs targets --all
cargo nxrs build --target esp32s3_qemu_mock
```

The [firmware tutorial](website/guide/firmware.md) shows how to boot and run the image. [Build a Blinky application](website/guide/blinky.md) introduces the first hardware capability. The [configuration guide](website/guide/profiles.md) explains how profiles select devices, software features and native settings.

## Architecture

<p align="center">
  <!-- Regenerate with: node docs/assets/render-architecture.mjs -->
  <img src="docs/assets/nxrs-architecture.svg" alt="Build-time profile selection and possible runtime paths from applications to services, HALs, Rust std and the target operating system." width="500">
</p>

An ordinary Rust application composes capabilities and services. HALs own device acquisition and lifetimes, while reusable drivers implement device protocols. The selected operating system supplies scheduling and native resources. Board profiles select hardware at build time.

Current embedded board targets use [Apache NuttX](https://nuttx.apache.org/) for its POSIX-oriented interfaces, scheduler, networking and drivers. Rust std supplies the familiar Rust API above those facilities. Host targets use their native operating systems.

## Supported platforms

| Environment | Platforms |
| --- | --- |
| 💻 Host development | Linux, macOS, Windows |
| 🔌 Embedded boards | Freenove ESP32-S3 WROOM, M5Stack CoreS3, Unit CamS3-5MP, Pico 2 W |
| 🧪 Nordic qualification | nRF5340 and nRF52840 cross-builds and emulation |
| 🌐 Browser | WebAssembly execution for compatible examples and models |

Capability availability and physical validation vary by target. See [platform guide and qualification](website/guide/status.md).

## Interactive examples

Explore complete applications in the browser, with emulated or replayed device inputs.

| Example | Explore |
| --- | --- |
| 📍 [Motion Tracker](https://yongkyuns.github.io/nxrs/guide/motion-tracker/) | Navigation, sensor replay, and BLE pairing |
| 📷 [Home Cam](https://yongkyuns.github.io/nxrs/guide/home-cam/) | Camera capture, image encoding, and streaming |
| ⌚ [Smartwatch](https://yongkyuns.github.io/nxrs/guide/smartwatch/) | Health readings, gestures, and paired controls |
| 🎙️ [Voice wearable](https://yongkyuns.github.io/nxrs/guide/voice-wearable/) | Audio capture, voice interaction, and data transfer |

The [sensor-bus tutorial](website/guide/sensor-bus.md) also demonstrates how different IMUs and buses can be selected through profiles while the application stays the same.

## Tests and evaluations

NXRS maintains host and target tests, firmware emulation, and physical measurements of performance and memory. The [performance guide](website/guide/performance.md) explains the resource model, and [Measure firmware resources](website/guide/measure.md) covers the analysis tools. See the [matched RTOS comparisons](docs/rtos-comparison.md) and [Rust std memory and image sizes](docs/rust-std-footprint.md) for measurements.

## Documentation and examples

| Resource | What you can find |
| --- | --- |
| 🧭 [Architecture](website/guide/overview.md) | Why Rust std and NuttX, portable interfaces and component ownership |
| 🚀 [Tutorials](website/guide/getting-started.md) | Learn with a first application and firmware examples |
| 🛠️ [How-to guides](website/guide/profiles.md) | Configure, build, test and measure firmware |
| 📚 [Rust API](https://yongkyuns.github.io/nxrs/api/) | Published interfaces and reusable components |
| 📖 [Technical reference](https://yongkyuns.github.io/nxrs/reference/) | Configuration, target support, implementation contracts and measurements |
| 🧪 [Testing and troubleshooting](website/guide/testing.md) | Test levels, qualification and common failures |
| ▶️ [All examples](website/guide/examples.md) | Small learning programs and complete applications |

For project development, see [contribution conventions](AGENTS.md), [security reporting](SECURITY.md), and [open issues](https://github.com/yongkyuns/nxrs/issues).

## License

NXRS is distributed under the [MIT license](LICENSE).
