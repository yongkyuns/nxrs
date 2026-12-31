# Current status

Before choosing NXRS for a product, check the exact behavior your design depends on. Availability in a profile, a host test, and a run on a physical board are different kinds of evidence. This page tells you what is implemented and links to the tests and limits for each target or component.

## Available components

| Area | What is available | Where to begin |
| --- | --- | --- |
| Application authoring | Ordinary Cargo packages, handwritten entry points, host execution, and external-workspace builds | [First application](getting-started.md#create-a-source-project) |
| Target integration | NuttX source builds, maintained Rust integration, native preparation, linking, and artifact checks | [Firmware tutorial](firmware.md) |
| Concurrency | Standard-library threads and synchronization, bounded messaging helpers, and explicit owner lifetimes | [Services](services.md) |
| Device access | Capability contracts, native providers, resource adapters, chip drivers, and named composition for supported device families | [Drivers and HALs](hardware.md) |
| Configuration | Native board defaults, product profiles, Cargo feature selection, ordered overlays and strict effective Kconfig checks | [Profiles](profiles.md) |
| Software I/O | Standard Rust file and socket APIs, plus optional camera replay and queued recording | [Networking and storage](standard-library.md#networking-and-storage) |
| Development tooling | Profile inspection, build records, host tests, selected target tests, and prepared Zed configuration | [Testing and debugging](testing.md) |

## Completed validation

Use the [test index](../../tests/README.md) to locate the relevant host, ABI, emulator and hardware checks. The [performance guide](performance.md) links measured delivery, resource and application results. These are tied to the tested image and environment; qualify the actual workload before making a deployment claim.

## Target configuration

Rust `std` integration uses maintained patches and target-specific build support. Select the board, OS configuration, device bindings, and resource budgets through the build frontend and profiles.

Run `cargo nxrs platforms` in the NXRS checkout to list the platform families. The table summarizes each family’s role. For a board you plan to use, check its [profile and bindings](profiles.md#inspect-a-profile-before-changing-it) and the relevant test evidence above.

| Family | Intended environment | Boundary to check |
| --- | --- | --- |
| `linux`, `macos`, `windows` | Native host development and implemented host providers | OS-specific capability availability and prerequisites |
| `wroom` | ESP32-S3 WROOM/Freenove NuttX products | The selected product, peripherals, memory, and boot configuration |
| `cores3` | M5Stack CoreS3 NuttX | Check the selected peripherals, wiring and [on-board tests](../../docs/m5stack-cores3.md). |
| `pico2w` | Pico 2 W / RP2350 NuttX | Check the selected radio, sensor and [firmware tests](../../tests/README.md). |
| `nrf5340`, `nrf52840` | Nordic NuttX | Cross-link and emulator fixtures exist; physical radio, sensors and power require device qualification. |
| `web` | Emscripten thread qualification | Worker/thread setup; hardware HALs remain unbound |

The ESP32-S3 and ARM QEMU profiles are explicit qualification inputs, separate from board-family defaults. Browser threading is a separate execution path from a stock `wasm32-unknown-unknown` build; blocking firmware entry points do not run on the browser UI thread. See [Browser threads](../../docs/emulation.md#browser-threads).

## Evaluate NXRS for a product

1. Run a small source application on the host and selected target.
2. List the APIs, devices, and lifecycle behavior the application requires.
3. Check each capability's provider and profile support, then exercise its actual device path.
4. Measure memory, scheduling, throughput, and failure recovery with the intended workload.
5. Keep the selected source revision, configuration, toolchain, image, and test records together.

This makes the missing work concrete: a new provider, BSP resource registration, an API gap, a runtime correction, or additional testing. The [architecture guide](overview.md) explains where each belongs.

## Ongoing work

Development continues on device support, component reuse, build integration, and performance and memory evaluation. The [repository issues](https://github.com/yongkyuns/nxrs/issues) track the active work.
