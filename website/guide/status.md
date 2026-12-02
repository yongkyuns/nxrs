# Current status

Before choosing NXRS for a product, check the exact behavior your design depends on. Availability in a profile, a host test, and a run on a physical board are different kinds of evidence. This page tells you what is implemented and links to the tests and limits for each target or component.

## Available components

| Area | What is available | Where to begin |
| --- | --- | --- |
| Application authoring | Ordinary Cargo packages, handwritten entry points, host execution, and external-workspace builds | [First application](first-application.md) |
| Target integration | NuttX source builds, maintained Rust integration, native preparation, linking, and artifact checks | [Firmware tutorial](firmware.md) |
| Concurrency | Standard-library threads and synchronization, bounded messaging helpers, and explicit owner lifetimes | [Services](services.md) |
| Device access | Capability contracts, native providers, resource adapters, chip drivers, and named composition for supported device families | [Drivers and HALs](hardware.md) |
| Configuration | Platform defaults, named profiles, inheritance, and ordered composition overlays | [Profiles](profiles.md) |
| Software I/O | Standard Rust file and socket APIs, plus optional camera replay and queued recording | [Networking and storage](io.md) |
| Development tooling | Profile inspection, build records, host tests, selected target tests, and prepared Zed configuration | [Testing and debugging](testing.md) |

## Completed validation

Existing validation includes host unit and integration tests, target build and ABI checks, firmware execution in the NuttX simulator and QEMU, and on-board evaluations. Measurements cover channel/event delivery, stacks, heap use, image size, and application workloads.

| Area | Tests and results |
| --- | --- |
| Rust/NuttX integration | [Standard-library integration](../../docs/nuttx-std.md) |
| Application and component behavior | [Repository test index](../../tests/README.md) |
| Simulator execution | [NuttX simulator](../../docs/nuttx-sim.md) |
| Emulated target execution | [NuttX QEMU](../../docs/nuttx-qemu.md) |
| Event delivery | [Channel performance](../../docs/std-channel-performance.md) |
| Resource use | [Memory and image size](../../docs/rust-std-footprint.md) |
| Reference comparisons | [Same-board RTOS results](../../docs/rtos-comparison.md) |

Start with the [performance guide](performance.md) to distinguish a result summary, a measurement method and a historical report. Each report records its tested configuration. Application-specific results are linked from [Examples](examples.md).

The [characterization campaign](../../tests/rtos-characterization/README.md) adds controlled messaging, memory, progress, and lifecycle observations. Read the results' source/image/configuration scope when using them. Historical reports retain their original cohorts; a later source change is not automatically covered by an earlier physical run.

## Target configuration

Rust `std` integration uses maintained patches and target-specific build support. Select the board, OS configuration, device bindings, and resource budgets through the build frontend and profiles.

Run `cargo nxrs platforms` in the NXRS checkout to list the platform families. The table summarizes each family’s role. For a board you plan to use, check its [profile and bindings](profiles.md#inspect-a-profile-before-changing-it) and the relevant test evidence above.

| Family | Intended environment | Boundary to check |
| --- | --- | --- |
| `linux`, `macos`, `windows` | Native host development and implemented host providers | OS-specific capability availability and prerequisites |
| `wroom` | ESP32-S3 WROOM/Freenove NuttX products | The selected product, peripherals, memory, and boot configuration |
| `cores3` | M5Stack CoreS3 NuttX configuration | The selected module/wiring and outstanding physical qualification |
| `pico2w` | Pico 2 W / RP2350 NuttX configuration | The selected radio, device, and firmware feature set |
| `web` | Emscripten thread qualification | Worker/thread setup; hardware HALs remain unbound |

The ESP32-S3 and ARM QEMU profiles are explicit qualification inputs, separate from board-family defaults. Browser threading is a separate execution path from a stock `wasm32-unknown-unknown` build; blocking firmware entry points do not run on the browser UI thread. See [Browser threads](../../docs/browser-threads.md).

## Evaluate NXRS for a product

1. Run a small source application on the host and selected target.
2. List the APIs, devices, and lifecycle behavior the application requires.
3. Check each capability's provider and profile support, then exercise its actual device path.
4. Measure memory, scheduling, throughput, and failure recovery with the intended workload.
5. Keep the selected source revision, configuration, toolchain, image, and test records together.

This makes the missing work concrete: a new provider, BSP resource registration, an API gap, a runtime correction, or additional testing. The [architecture guide](overview.md) explains where each belongs.

## Ongoing work

Development continues on device support, component reuse, build integration, and performance and memory evaluation. The [repository issues](https://github.com/yongkyuns/nxrs/issues) track the active work.
