# Current status

This reference lists NXRS target families and their current support boundaries. Profile availability, successful compilation, emulated execution and physical board tests provide different evidence. The linked test records identify the tested configurations.

<span id="available-components"></span>

## Completed validation

Use the [test index](../../tests/README.md) to locate the relevant host, ABI, emulator and hardware checks. The [RTOS comparison](design-tradeoffs.md) and [Rust std footprint study](../../docs/rust-std-overhead.md) describe measured timing and resource costs. These are tied to the tested image and environment; qualify the actual workload before making a deployment claim.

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

<span id="evaluate-nxrs-for-a-product"></span>

For application evaluation and target verification, use [Testing and troubleshooting](testing.md) and [Measure firmware resources](measure.md).

## Ongoing work

Development continues on device support, component reuse, build integration, and performance and memory evaluation. The [repository issues](https://github.com/yongkyuns/nxrs/issues) track the active work.
