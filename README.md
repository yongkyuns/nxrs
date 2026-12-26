<h1 align="center">
  <img src="docs/assets/nxrs-logo.png" alt="NXRS" width="360">
</h1>

<p align="center">
  <a href="https://github.com/yongkyuns/nxrs/actions/workflows/portable.yml"><img src="https://github.com/yongkyuns/nxrs/actions/workflows/portable.yml/badge.svg?branch=main" alt="Portable services CI"></a>
  <a href="https://github.com/yongkyuns/nxrs/actions/workflows/security.yml"><img src="https://github.com/yongkyuns/nxrs/actions/workflows/security.yml/badge.svg?branch=main" alt="Security checks"></a>
  <a href="https://github.com/yongkyuns/nxrs/actions/workflows/website.yml"><img src="https://github.com/yongkyuns/nxrs/actions/workflows/website.yml/badge.svg?branch=main" alt="Website build and deployment"></a>
  <a href="LICENSE"><img src="https://img.shields.io/badge/license-MIT-73B9E2" alt="MIT license"></a>
</p>

<p align="center">
  <a href="https://yongkyuns.github.io/nxrs/">Website</a> ·
  <a href="https://yongkyuns.github.io/nxrs/guide/getting-started/">Getting started</a> ·
  <a href="https://yongkyuns.github.io/nxrs/guide/start-here/">User guide</a> ·
  <a href="https://yongkyuns.github.io/nxrs/guide/motivation/">Why NXRS?</a> ·
  <a href="https://yongkyuns.github.io/nxrs/api/">Rust API</a> ·
  <a href="https://yongkyuns.github.io/nxrs/reference/">Engineering reference</a>
</p>

**NXRS is an experimental, general-purpose Rust firmware development environment built on [Apache NuttX](https://nuttx.apache.org/).**

Write a Cargo application using ordinary Rust `std`, run it on your computer, and build the same source for NuttX. NuttX supplies the RTOS and board support. NXRS supplies the Rust integration, peripheral interfaces, and profiles that connect an application to a target.

## Getting started

Install Git, Rust through rustup, and the native build tools for [Linux, macOS, or Windows](website/guide/getting-started.md#install-the-host-tools). Then run the checked-in greeting on your computer.

```sh
git clone https://github.com/yongkyuns/nxrs.git
cd nxrs
cargo run --locked --manifest-path website/examples/basic-firmware/Cargo.toml --bin hello
```

The program prints `Hello from NXRS`. This example needs no board or target tools. Next, [create your own Cargo package](website/guide/first-application.md) and [boot it in QEMU](website/guide/firmware.md). The QEMU walkthrough uses Ubuntu 24.04 on x86-64.

## Why this project?

Firmware often needs the same device access, storage, and communication on several boards. Keeping application behavior in Cargo packages and board choices in profiles makes that behavior easier to test and reuse. Reusable components can run synchronously in the caller or own a thread when they need to make progress independently. Read the [design rationale](website/guide/motivation.md) and check [what has been validated](website/guide/status.md) for the target you plan to use.

## Architecture

<!-- Regenerate both themes with: node docs/assets/render-architecture.mjs -->
<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/assets/nxrs-architecture-dark.svg">
  <img src="docs/assets/nxrs-architecture.svg" alt="NXRS architecture: reusable Rust firmware uses Rust std and peripheral interfaces above the NuttX RTOS and BSP. Platform profiles select hardware bindings at build time." width="1200">
</picture>

- **NuttX** provides scheduling, board support, controller drivers, and native resources.
- **Rust std and peripheral wrappers** expose OS facilities and hardware access to Rust.
- **Drivers, HALs, services, and applications** separate device protocols, capabilities, reusable behavior, and product composition.
- **Profiles and overlays** select devices, resources, and target configuration. NuttX retains native pin and controller setup.

Use `std` directly for operations it already describes. A handwritten Rust `main()` constructs the components needed by an application; there is no required generated application graph.

See the [architecture overview](website/guide/overview.md), [services guide](website/guide/services.md), and [hardware guide](website/guide/hardware.md).

## Building firmware

Run `cargo nxrs` from the NXRS checkout. You can inspect the available applications and platforms and resolve a build plan before installing target tools.

```sh
cargo nxrs apps
cargo nxrs platforms
cargo nxrs build std_demo-esp32s3_qemu_mock --dry-run
```

After installing the [target prerequisites](website/guide/firmware.md#prepare-ubuntu), remove `--dry-run` to build the image. The [build workflow](website/guide/build-system.md) explains where to find the image and the record of its inputs.

The native NuttX `defconfig` supplies board defaults. Profiles and overlays select product-specific hardware, Cargo features and native settings. NXRS validates authored board defaults and explicit product requirements against the effective NuttX configuration.

The [sensor-bus tutorial](website/guide/sensor-bus.md) runs the same acquisition application with BMI270 and LSM6DSO sensors over I²C and SPI in QEMU and the browser, showing how the profile determines the generated Rust implementation.

Use `cargo nxrs config event_demo-cores3` to search, review, and save settings for a selected build. The [configuration guide](website/guide/profiles.md#configure-nuttx) covers setting ownership, Save & sync, and scriptable checks. The next ordinary build consumes the saved settings.

## Tests and evaluations

Basic validation includes host tests, target build and ABI checks, simulator/QEMU execution, and on-board performance and memory evaluations.

```sh
cargo test --locked
python3 tools/check-architecture.py
```

Start with the [performance guide](website/guide/performance.md) to choose a measurement, or read the findings by question:

| Question | Read |
| --- | --- |
| How do delivery, RAM and deadlines compare with Zephyr and Embassy? | [RTOS comparison results](docs/rtos-comparison.md) |
| What do bounded Rust channels cost and how do they wait? | [Channel behavior and performance](docs/std-channel-performance.md) |
| How much do shared timestamps cost on both ESP32-S3 cores? | [Shared SYSTIMER measurements](docs/nuttx-memory-qualification.md#shared-esp32-s3-diagnostic-clock) |
| What consumes RAM and flash as services are added? | [Memory and image size](docs/rust-std-footprint.md) |
| Which tests can I run? | [Test and fixture index](tests/README.md) |

Each summary states the tested workload, useful conclusion and measurement limits. The physical CoreS3 diagnostic clock now takes a median of 168 CPU cycles (0.70 µs) per isolated read, with ordered timestamps verified across both cores and a hardware counter rollover. See [current target validation](website/guide/status.md#completed-validation) for the latest camera and recorded-navigation qualifications.

## Documentation and examples

| If you want to… | Start here |
| --- | --- |
| Design, configure, or debug an application | [User guide task index](website/guide/start-here.md#choose-your-next-task) |
| Find a library or look up a Rust type | [Rust API reference](https://yongkyuns.github.io/nxrs/api/) |
| Adapt a runnable program | [Examples](website/guide/examples.md) |
| Understand source ownership or check target evidence | [Engineering reference](docs/README.md) |

See [AGENTS.md](AGENTS.md) for implementation conventions, [SECURITY.md](SECURITY.md) for vulnerability reporting, and [website maintenance](website/README.md) for site changes.

## License

See [LICENSE](LICENSE).
