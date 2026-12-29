# Device emulation and simulation

Which parts of your firmware need to run to reproduce a fault? A recorded sensor session can exercise an application's data processing. A modeled I²C device can also exercise its chip driver. A CPU emulator can boot a target image and test its interrupt handling. NXRS uses all three approaches, with different costs and coverage.

Choose the smallest execution environment and device boundary that exercise the behavior you need to verify. The production app keeps its normal capability interfaces, ownership and lifecycle. Profiles and test overlays select the device models and resources.

## Choose an execution level

<figure class="architecture-art">
  <img class="theme-light" src="../../docs/assets/nxrs-emulation-levels.svg" alt="Three firmware stacks. CPU instruction emulation runs the application, services, capability HALs, chip and bus drivers, and NuttX kernel above MCU and device models. NuttX SIM runs these same layers above SIM device models. A HAL-level test uses application and services above a mock or replay HAL and the selected runtime.">
  <img class="theme-dark" src="../../docs/assets/nxrs-emulation-levels-dark.svg" alt="Three firmware stacks. CPU instruction emulation runs the application, services, capability HALs, chip and bus drivers, and NuttX kernel above MCU and device models. NuttX SIM runs these same layers above SIM device models. A HAL-level test uses application and services above a mock or replay HAL and the selected runtime.">
  <figcaption>Each stack illustrates a different place to introduce controlled inputs. Orange marks the modeled boundary. Other resources in the same image can use different boundaries. <a href="../../docs/assets/nxrs-emulation-levels.svg">Open the execution diagram</a>.</figcaption>
</figure>

| Approach | Use it to verify | Trade-offs |
| --- | --- | --- |
| CPU instruction emulation (Renode, QEMU or ESP-EMU) | Target image boot, CPU-specific code, interrupt and scheduler interactions, native ABI, modeled peripheral I/O | Runs the actual target instructions. Execution and device emulation consume host time. Coverage depends on the MCU and peripheral models. |
| NuttX SIM (native or WebAssembly) | NuttX scheduler, synchronization, POSIX calls, resource ownership, chip protocols and native driver interfaces | Compiles for the host CPU or WebAssembly and avoids instruction-by-instruction simulation. Device models supply lower-level inputs. The current browser port has one simulated CPU and a virtual clock advancing at idle. |
| Capability HAL fixture (mock or replay) | Application and service contracts, data processing, overload, faults and lifecycle, using controlled typed inputs | Fast, portable and repeatable. The selected mock or replay capability supplies data at its public API, skipping its physical device protocol and driver path. |
| Physical board | Actual pin wiring, bus bandwidth, device interrupts, CPU cycles, memory use, radio operation and persistent storage | Measures the deployed configuration. Requires hardware and a defined workload. |

A capability fixture can run on a physical board, in a CPU emulator, in NuttX SIM or in a host test. These are independent choices. The full Motion Tracker browser replay, for example, runs NuttX SIM with the sensor replay HALs and real NuttX display, touch and BLE interfaces.

In a modeled NuttX I²C lower half, the chip protocol driver and the native resource calls above that lower half execute. The fixture implements the bus transactions in software, including when the CPU itself is emulated. For MCU register-level controller behavior, use instruction-level software-in-the-loop (SIL) with a model of the selected MCU peripheral. NXRS uses QEMU for ESP32-S3 and Arm MPS2 tests, and Renode for nRF52840 Nordic MCU tests. NuttX SIM remains useful for device-protocol and application integration tests.

The [Nordic Renode tests](../../tests/nuttx-std/renode/README.md) exercise native tickless wake, PDM EasyDMA and UART H4 BLE. Voice Wearable records over native PDM and GPIO. Smartwatch uses native TWIM temperature, LCDDEV and UINPUT. Both retain records through modeled external MTD across fresh boots. Their connected qualification uses the same H4/TLS peer with modeled credentials and entropy, and tests authenticated recording transfer and reconnect. Physical credential and RNG providers, flash, display, radio behavior and nRF5340 dual-core execution need their respective models or hardware.

## Build and run

All three NuttX execution environments start with `cargo nxrs build`. Select the board and device bindings using the profile and test overlays. The host runner then loads the build artifact and connects the modeled devices. App and service code use ordinary capability APIs in each environment.

| Execution | Build target | Run and connect devices |
| --- | --- | --- |
| Renode | Native Nordic NuttX ELF | Renode board description and monitor commands |
| QEMU | Native target NuttX image | QEMU machine and device adapters |
| NuttX SIM | Native host or WebAssembly NuttX executable | SIM runner and native lower-half interfaces |

The flow is the same for each environment:

1. Resolve the app, profile and any overlays with the existing build tool.
2. Build the firmware against the selected NuttX configuration and device bindings.
3. Launch the matching runner with the build output and test inputs.

Start with the real board profile when the emulator models that board. Add a fixture overlay for each modeled resource that requires a different native binding. The DevKit IMU test shares the physical qualification’s board and sensor profile and replaces I²C and GPIO lower halves. For the SPI and LSM6DSO variants, it applies the same physical sensor overlays before the fixture overlay. The CoreS3 tracker uses a DevKit CPU proxy in QEMU, and the nRF5340 wearables use an nRF52840 DK proxy in Renode. Their test profiles reuse production chip declarations and explicitly select modeled resources. Keep emulator-specific machine definitions, model fixes and host adapters in the corresponding test fixtures. The shared recording storage registration and LCDDEV panel fixture, for example, are compiled into both Nordic Renode and NuttX SIM images. Only the runner supplies the emulator's memory and input transport.

The [testing guide](testing.md) also describes portable unit tests, build and ABI checks, which address narrower parts of a firmware change.

## Reuse the models

Keep device behavior independent of its connection to the execution environment. A model can own a register image, FIFO, response bytes or a panel frame. Its transport adapter supplies the particular memory, bus or UART operations. The model can then serve a second runtime where the same device contract is available.

<figure class="architecture-art">
  <img class="theme-light" src="../../docs/assets/nxrs-emulation-model-reuse.svg" alt="Shared native device fixture source is compiled into either a CPU-emulated image or a NuttX SIM image. Each image connects through an execution-specific memory and UART bridge to shared browser H4, TLS, panel and touch peers.">
  <img class="theme-dark" src="../../docs/assets/nxrs-emulation-model-reuse-dark.svg" alt="Shared native device fixture source is compiled into either a CPU-emulated image or a NuttX SIM image. Each image connects through an execution-specific memory and UART bridge to shared browser H4, TLS, panel and touch peers.">
  <figcaption>The tracker fixtures demonstrate reuse both inside NuttX and on the host. The dashed connections select the same source at build time. The bridges connect device memory and UART traffic to the same browser components. <a href="../../docs/assets/nxrs-emulation-model-reuse.svg">Open the device model diagram</a>.</figcaption>
</figure>

Native NuttX SIM profiles share the host target settings in [`nuttx-sim`](../../tests/profiles/nuttx-sim.toml). The native and WebAssembly tracker profiles share the CoreS3 IMU, GNSS and battery declarations with QEMU. An overlay connects those declarations to the SIM UART and I²C model. Smartwatch SIM shares the Nordic temperature and optical chip settings. The voice SIM fixture uses an AXP2101 power model. Nordic Renode tests the nPM1300 driver with the wearable application.

The [Motion Tracker native device fixture](../../tests/nuttx-std/tracker-sim/devices.c) registers modeled devices through the normal NuttX lower-half interfaces, including I²C, SPI and settings storage. Native SIM, QEMU and browser firmware builds reuse that fixture source.

The [native H4 UART helper](../../tests/nuttx-std/tracker-sim/h4_uart.h) shares registration and the RAM ring layout. The [QEMU host adapter](../../tests/nuttx-std/tracker-sim/qtest.py) supplies memory and UART access through QTest, while the [WebAssembly RAM UART adapter](../../tests/browser/nuttx-sim/ram-uart.mjs) carries bytes using the same ring format. The [shared H4 peer](../../tests/nuttx-std/tracker-sim/h4_peer.py) also connects to Renode’s UART socket. Higher-level device peers consume the same HCI packet stream independently of the memory-access mechanism.

In the browser, the shared [tracker peer](../../tests/browser/tracker-demo/tracker-peer.mjs) connects the H4 controller, display and touchscreen components to the app protocol. The [browser SIM port](../../tests/browser/nuttx-sim/README.md) handles the kernel's task contexts and host clock separately from these models.

Use test profiles and overlays to choose device instances and resources. Keep model state, injected failures, transport endpoints and expected results in the test fixtures. Drivers, HALs and services retain their existing typed contracts and lifecycle rules. Record which model and boundary a test actually exercises.

## See the performance difference

The [Motion Tracker demo](motion-tracker.md) is an example of selecting a shallower execution environment for a long recording. Its quick scenario uses the two-core ESP32-S3 instruction emulator. Its recorded drive uses single-core NuttX SIM compiled to WebAssembly and supplies both IMU sessions and GNSS through the playback HALs. Display, touch, BLE and TLS still execute through the firmware.

On the Mac, the full 35-minute 48-second recording took the following wall-clock time in Chromium in the earlier summary-only comparison.

| Test configuration | Elapsed time |
| --- | ---: |
| ESP32-S3 instruction emulator with dashboard and simulated BLE | 9 min 42 s |
| NuttX SIM with complete dashboard and simulated BLE | 10.43 s median of three runs |

The full SIM demo processed 431,290 fusion inputs, produced 25,089 fusion outputs with zero continuity resets or queue drops, and exchanged 88 map replies over BLE/TLS. It completed the recording about 56 times faster than the previous full instruction emulator. The tests exercise a mixed set of modeled boundaries. Their elapsed playback time measures browser simulation throughput. Physical board cycle counts, interrupt deadlines, electrical timing and radio behavior require matched board measurements.

See the [reproducible firmware build and playback verification](../../tests/browser/tracker-demo/README.md#build-the-recorded-drive) for the commands and further scope.

## Pick a fixture to start

The following commands build and run the normal firmware using the same entry
points as CI. Each runner can also execute an existing firmware image for
debugging.

```sh
python3 tests/nuttx-std/tracker-sim/native.py --build-dir target/nuttx-sim-tracker
python3 tests/nuttx-std/imu-qemu/run.py --build-dir target/imu-qemu --sensor bmi270 --bus spi
bash tests/nuttx-std/renode/qualify.sh drivers
bash tests/nuttx-std/renode/qualify.sh wearables
```

Choose the matching tool environment below before running. For QEMU, source
`target/qemu-tools/environment.sh` in your shell. The QEMU workflow
runs peripheral, tracker I/O and tracker connectivity jobs separately using
one prepared tracker emulator. The Renode workflow runs the driver and
wearable scenarios independently.


- [Run Nordic firmware in Renode](../../tests/nuttx-std/renode/README.md) to exercise native RTC interrupts, PDM, BLE H4, and the wearable application tests.
- [Build firmware for QEMU](firmware.md) to boot a target image and explore the NuttX shell.
- [Native NuttX SIM qualification](../../docs/nuttx-sim.md) runs modeled devices and fault/recovery scenarios on a host.
- [Sensor playback](../../tools/sensor-playback.md) provides recorded measurements through normal capability sessions, including on physical hardware.
- [IMU bus tutorial](sensor-bus.md) runs the same application with different sensor drivers and bus fixtures.
- [Processor-in-the-loop controller test](../../tests/microduck-pil/README.md) closes the loop between a physical controller and a host dynamics model.

Use the selected target's resource checks and [performance measurement guidance](performance.md) before making hardware budget claims. Record exact profile and overlay order, source revisions, model inputs, admitted sample counts, simulated duration and observed wall time so later tests can reproduce the result.
