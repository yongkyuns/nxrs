# Device emulation and simulation

Which parts of your firmware need to run to reproduce a fault? A recorded sensor session can exercise an application's data processing. A modeled I²C device can also exercise its chip driver. A CPU emulator can boot a target image and test its interrupt handling. NXRS uses all three approaches, with different costs and coverage.

Choose the smallest execution environment and device boundary that exercise the behavior you need to verify. The production app keeps its normal capability interfaces, ownership and lifecycle. Profiles and test overlays select the device models and resources.

## Choose an execution level

<figure class="architecture-art architecture-art--compact">
  <img src="../../docs/assets/nxrs-emulation-levels.svg" alt="Three firmware stacks. CPU instruction emulation runs the application, services, capability HALs, chip and bus drivers, and NuttX kernel above MCU and device models. NuttX SIM runs these same layers above SIM device models. A HAL-level test uses application and services above a mock or replay HAL and the selected runtime.">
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

<span id="build-and-run"></span>

The [test guide](testing.md#run-firmware-in-an-emulator) explains how to launch the matching fixture.

## Reuse the models

Keep device behavior independent of its connection to the execution environment. A model can own a register image, FIFO, response bytes or a panel frame. Its transport adapter supplies the particular memory, bus or UART operations. The model can then serve a second runtime where the same device contract is available.

<figure class="architecture-art">
  <img src="../../docs/assets/nxrs-emulation-model-reuse.svg" alt="Shared native device fixture source is compiled into either a CPU-emulated image or a NuttX SIM image. Each image connects through an execution-specific memory and UART bridge to shared browser H4, TLS, panel and touch peers.">
  <figcaption>The tracker fixtures demonstrate reuse both inside NuttX and on the host. The dashed connections select the same source at build time. The bridges connect device memory and UART traffic to the same browser components. <a href="../../docs/assets/nxrs-emulation-model-reuse.svg">Open the device model diagram</a>.</figcaption>
</figure>

For example, the [Motion Tracker device models](../../tests/nuttx-std/tracker-sim/devices.c) register I²C, SPI and storage through normal NuttX lower-half interfaces. The same model code can run in a target CPU emulator or a NuttX SIM image. A UART H4 peer handles Bluetooth controller messages independent of whether the transport uses QEMU memory, a Renode UART socket or the browser memory adapter. The [emulation reference](../../docs/emulation.md) describes these runner and model interfaces.

Use test profiles and overlays to choose device instances and resources. Keep model state, injected failures, transport endpoints and expected results in the test fixtures. Drivers, HALs and services retain their existing typed contracts and lifecycle rules. Record which model and boundary a test actually exercises.

## See the performance difference

The [Motion Tracker demo](motion-tracker.md) is an example of selecting a shallower execution environment for a long recording. Its quick scenario uses the two-core ESP32-S3 instruction emulator. Its recorded drive uses single-core NuttX SIM compiled to WebAssembly and supplies both IMU sessions and GNSS through the playback HALs. Display, touch, BLE and TLS still execute through the firmware.

Choose the recorded drive for accelerated playback. The live sensor scenario exercises the CPU instruction emulator. Browser playback throughput depends on the host and the selected device models. For the matched instruction-emulator and SIM measurements, see the [recorded-drive reference](../../tests/browser/tracker-demo/README.md#build-the-recorded-drive). Use physical boards to measure CPU time, interrupt latency and electrical or radio timing.

<span id="pick-a-fixture-to-start"></span>

For runnable target fixtures, see [Run firmware in an emulator](testing.md#run-firmware-in-an-emulator).
