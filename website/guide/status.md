# Current status

This reference lists NXRS target families and their current support boundaries. Profile availability, successful compilation, emulated execution and physical board tests provide different evidence. The linked test records identify the tested configurations.

<span id="available-components"></span>

## Completed validation

Use the [test index](../../tests/README.md) to locate the relevant host, ABI, emulator and hardware checks. The [RTOS comparison](design-tradeoffs.md) and [Rust std footprint study](../../docs/rust-std-overhead.md) describe measured timing and resource costs. These are tied to the tested image and environment; qualify the actual workload before making a deployment claim.

## Target configuration

Rust `std` integration uses maintained patches and target-specific build support. Select the board, OS configuration, device bindings, and resource budgets through the build frontend and profiles.

Run `cargo nxrs platforms` in the NXRS checkout to list the platform families. The table summarizes each family’s role. For a board you plan to use, check its [profile and bindings](profiles.md#inspect-a-profile-before-changing-it) and the relevant test evidence above.

<aside class="doc-callout" role="note">

**<span class="task-icon" aria-hidden="true">💡</span>Qualification scope**

These are representative starting points. The evidence links identify the measured revisions and configurations; they do not establish that every peripheral on a board is qualified.

</aside>

| Target and starting profile | Documented evidence | First run and limits |
| --- | --- | --- |
| `linux`, `macos`, `windows` | Host and portable contract tests | [First host program](getting-started.md). Check OS-specific capability availability. |
| ESP32-S3 QEMU, `esp32s3_qemu_mock` | Target build and emulated NuttX execution | [First firmware](firmware.md). The profile selects modeled devices. |
| WROOM, `wroom_blinky` | Target link and QEMU LED execution; [physical RTOS study](../../docs/rtos-comparison.md#message-delivery-on-wroom), November 17, 2026 | [WROOM Blinky](blinky.md#6-run-the-same-image-on-wroom-1). Physical LED observation remains outstanding; camera evidence uses separate profiles. |
| CoreS3, `m5stack_cores3_blinky` | Target build; previously observed red charge indicator ([LED qualification](../../hal/led/README.md#tests-and-evidence-limits)) | [CoreS3 Blinky](blinky.md#cores3-physical-led). For dual IMU/GNSS, use the [M135 tracker setup](../../docs/m5stack-cores3.md). The current LED binding still needs a physical rerun. |
| Pico 2 W, `pico2w_blinky` | Target link and [physical scheduler, messaging and timer characterization](../../tests/rtos-characterization/PHYSICAL-RESULTS.md) | [Pico 2 W Blinky](blinky.md#pico-2-w). Physical visible blinking remains outstanding. |
| Nordic, `nrf5340-dk-smartwatch`, `nrf52840-dk` | Target cross-builds and [Renode qualification](../../tests/nuttx-std/renode/qualify.sh) | Physical radio, sensors and power still need qualification. |
| Browser, `web` | [Emscripten thread qualification](../../docs/emulation.md#browser-threads) and separate interactive examples | [Try firmware in the browser](examples.md). Native hardware HALs remain unbound for browser threading. |

The ESP32-S3 and ARM QEMU profiles are explicit qualification inputs, separate from board-family defaults. Browser threading is a separate execution path from a stock `wasm32-unknown-unknown` build; blocking firmware entry points do not run on the browser UI thread. See [Browser threads](../../docs/emulation.md#browser-threads).

<span id="evaluate-nxrs-for-a-product"></span>

For application evaluation and target verification, use [Testing and troubleshooting](testing.md) and [Measure firmware resources](measure.md).

## Ongoing work

Development continues on device support, component reuse, build integration, and performance and memory evaluation. The [repository issues](https://github.com/yongkyuns/nxrs/issues) track the active work.
