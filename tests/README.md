# Test and fixture index

Choose a fixture for the firmware behavior or resource cost you want to verify. For performance comparisons, see the [performance guide](../website/guide/performance.md) and [RTOS comparison results](../docs/rtos-comparison.md). The [architecture](../docs/architecture.md#test-firmware-with-emulated-devices) explains where to connect recorded inputs and device models.

## Run firmware behavior tests

Use [device emulation and simulation](../website/guide/emulation.md) to choose
which part of the firmware to exercise. Native NuttX SIM is the first choice
for repeatable application and service behavior through the kernel and native
device interfaces. Use QEMU or Renode for MCU-specific execution.

| Test | Build and execute |
| --- | --- |
| Tracker on native NuttX SIM | `python3 tests/nuttx-std/tracker-sim/native.py --build-dir target/nuttx-sim-tracker` |
| Smartwatch activity, optical and history | `python3 tests/nuttx-std/smartwatch/sim.py --build-dir target/nuttx-sim-watch --history` (also run with `--activity` and `--optical`) |
| Voice Wearable recording | `python3 tests/nuttx-std/voice/sim.py --build-dir target/nuttx-sim-voice` |
| IMU on ESP32-S3 QEMU | `python3 tests/nuttx-std/imu-qemu/run.py --build-dir target/imu-qemu --sensor bmi270 --bus i2c` |
| Compact Home Cam on Cortex-M33 QEMU | [Prepare the clip, build and run](nuttx-std/camera-pil/README.md#cortex-m33-qemu-check) |
| Tracker storage under BLE, display and cellular load | [Archive fault and recovery](../app/motion-tracker/README.md#persistent-logs-on-microsd) (`persistent_logs.py --storage-fault io` or `full`) |
| Microduck UART and MuJoCo controller | [Emulated UART and closed loop](microduck-dynamixel/README.md#run-with-emulated-devices) |
| Nordic dual-core transport | [Native two-process RPMsg HCI](nuttx-std/nordic-rptun/README.md#native-rptun-startup-and-reconnect-test) |
| Browser NuttX SIM | [Build and verify the complete recorded drive](browser/tracker-demo/README.md#build-the-recorded-drive) |
| Nordic native drivers | `bash tests/nuttx-std/renode/qualify.sh drivers` |
| Nordic wearable products | `bash tests/nuttx-std/renode/qualify.sh wearables` |

Install the [NuttX SIM tools](../docs/emulation.md#nuttx-sim), [QEMU tools](../docs/emulation.md#nuttx-qemu)
or [Renode tools](nuttx-std/renode/README.md) first. For QEMU, source
`target/qemu-tools/environment.sh` in your shell. The runners build through
`cargo nxrs build` and also accept an existing firmware build for debugging.
The board profile and overlays select devices. Fixtures supply model inputs,
drive the scenarios and verify results independently of the firmware.
CI runs the native tracker and wearable cases in the NuttX simulator workflow,
including the two-process RPMsg test. The ESP32-S3 QEMU workflow runs the
tracker archive under capacity pressure and injected write faults. The Microduck
workflow runs native UART and MuJoCo tests for both buses. The Pico 2 workflow
runs the compact camera fixture, and the Website workflow rebuilds and verifies
the browser firmware from the pinned source recording.

## Current measurement and qualification paths

| I want to… | Fixture | Scope |
| --- | --- | --- |
| Compare std, NuttX POSIX and Zephyr queues | [MPSC comparison](mpsc-comparison/README.md) | Same Rust workload; separate images on each board |
| Evaluate messaging, resources, progress and recovery together | [RTOS characterization](rtos-characterization/README.md) | Fixed campaign and [physical results](rtos-characterization/PHYSICAL-RESULTS.md) |
| Measure std workers, inboxes and multi-queue selection | [Ordinary Rust RAM](ram-footprint-std/README.md) | Owner/queue scaling and lifecycle, with host and target observers |
| Find hidden allocation or retained memory | [Allocation probes](../docs/memory-qualification.md) | Rust allocator boundary; separate [NuttX heap/stack checks](../docs/nuttx-memory-qualification.md) |
| Check Nordic signed image size and recovery | [Nordic MCUboot qualification](nuttx-std/nordic-boot/README.md) | Native loader/app link and independent flash models |
| Exercise wearable presentation without hardware | [Smartwatch host lab](../app/smartwatch/README.md#try-the-watch-without-hardware) | Scripted input, RGB565 pixels, damage and partial transfer recovery |
| Check Microduck policy correctness and compute cost | [Microduck controller](../app/microduck/README.md) | ONNX reference values, Rust allocation checks and CoreS3 profiling; deterministic inputs, no motor traffic |
| Measure wall-clock steps, adjustment and monotonic time | [Clock control qualification](nuttx-std/clock-control/README.md) | MPS2-AN521 QEMU with an independent timer; separate API and behavior gates |
| Qualify repaired software slewing and concurrent sleeps | [Public time adjustment](nuttx-std/time-adjustment/README.md) | Public NuttX API, controlled QEMU time, and native before/after regressions |
| Qualify priority progress, overload and joined shutdown | [Owner qualification](owner-qualification/README.md) | Finite owner controls; read its input and target boundaries |
| Check native C/Rust service lifecycle | [Service qualification](service-qualification/README.md) | Lean LED fixture, delivery, restart and faults |

## Diagnostic and historical comparisons

Use these to reproduce a specific experiment, keeping its configuration separate from current measurements.

| Suite | Question |
| --- | --- |
| [Event services](event-services-comparison/README.md) | Native NuttX C/Rust, Zephyr C and Embassy execution/storage comparison |
| [Service footprint](service-footprint/README.md) | Before/after startup, output, worker and queue costs |
| [Arithmetic parity](arithmetic-parity/README.md) | Compiler correctness and arithmetic performance controls |
| [Thread-Metric foundation](../docs/rtos-benchmarking.md) | Native primitives and limits of comparison with the external report |
| [Historical Zephyr](zephyr-comparison/README.md) / [Embassy](embassy-comparison/README.md) | Older producer/worker/reply workload, separate from event services |

## Run a fixture's host checks

Run a fixture's Python tests by replacing the suite path in this example:

```sh
python3 -m unittest discover -s tests/event-services-comparison -p 'test_*.py'
```

Optional Linux host checks may require GCC, Rust and mounted `/dev/mqueue`; see
the fixture guide. Shared `rtos_harness` ownership: `images.py` handles ELF and
ESP-IDF aliases; `zephyr.py` handles Zephyr pins and target guards; `device.py`
handles serial, restore and markers; `matrix.py` handles case order and session
restore. These are workload-neutral utilities, not another measured suite.
