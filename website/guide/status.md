# Platforms and qualification

<span id="current-status"></span>

Which board should you start with? Choose a general-purpose board for peripheral experiments, or one with a built-in camera, display or sensors to develop a product. This guide introduces the hardware, NXRS profiles and tests for each board.

The listed memory sizes and clock speeds are manufacturer specifications. Usable memory and operating frequency depend on the selected firmware. The test links identify the configurations NXRS has exercised.

## Freenove ESP32-S3 WROOM

<figure class="board-figure">
  <img src="../../docs/assets/platforms/freenove-esp32s3.webp" width="1000" height="800" alt="Freenove ESP32-S3-WROOM camera development board with two USB-C connectors and a camera ribbon socket" loading="lazy">
  <figcaption>Freenove camera development board.</figcaption>
</figure>

A general-purpose development board with exposed GPIO and an OV2640 camera connection. The two USB-C ports provide native USB and a separate serial interface for development. This is a useful board for learning NuttX, experimenting with peripherals and developing a network camera.

- **Processor:** Dual-core Xtensa LX7, up to 240 MHz.
- **Memory:** 512 KiB internal SRAM and 8 MiB PSRAM. Flash capacity varies with the module; the [signed camera profile](../../platform/nuttx/esp32s3/wroom/profiles/esp32s3-camera-stream-mcuboot.toml) expects 16 MiB.
- **Connectivity:** 2.4 GHz Wi-Fi, Bluetooth LE, GPIO, SPI, I²C and UART.

Start with [WROOM Blinky](blinky.md#6-run-the-same-image-on-wroom-1) using `wroom_blinky`, or build [Home Cam](home-cam.md#use-a-physical-camera). Physical tests cover [RTOS message delivery](../../docs/rtos-comparison.md#message-delivery-on-wroom) and [concurrent video and detection](../../docs/camera-performance.md#concurrent-video-and-detection-results). The Blinky image has also run in QEMU; its visible LED observation on hardware remains outstanding.

[Board documentation](https://store.freenove.com/products/fnk0085) · [ESP32-S3 specifications](https://www.espressif.com/en/products/socs/esp32-s3)

## M5Stack CoreS3

<figure class="board-figure board-figure--diagram">
  <a href="../../docs/assets/platforms/cores3.webp"><img src="../../docs/assets/platforms/cores3.webp" width="800" height="800" alt="M5Stack CoreS3 with its touchscreen and labeled front and rear interfaces, including the expansion base" loading="lazy"></a>
  <figcaption>CoreS3 with its expansion base. Select the image to inspect the labeled interfaces.</figcaption>
</figure>

CoreS3 packages the ESP32-S3 with a touchscreen, motion sensors, camera, microphone, speaker and power management. The stackable M-Bus connector allows a product to add devices such as a GNSS receiver without designing a new carrier board.

- **Processor and memory:** Dual-core Xtensa LX7 up to 240 MHz, 512 KiB internal SRAM, 16 MiB flash and 8 MiB PSRAM.
- **Display:** 2-inch, 320 × 240 color touchscreen.
- **Peripherals:** BMI270 IMU, BMM150 magnetometer, camera, stereo microphones, speaker, microSD and battery management.
- **Connectivity:** 2.4 GHz Wi-Fi and Bluetooth LE.

The [Motion Tracker](motion-tracker.md) uses the CoreS3 with the M135 GNSS module, which adds a u-blox NEO-M9N and a second BMI270. See the [physical wiring and test results](../../docs/m5stack-cores3.md) for display, sensor acquisition and BLE operation. The [CoreS3 LED profile](blinky.md#cores3-physical-led) builds successfully; the current charge-indicator binding needs a physical rerun.

[CoreS3 hardware](https://docs.m5stack.com/en/core/CoreS3) · [M135 GNSS module](https://docs.m5stack.com/en/module/Module_GNSS)

## M5Stack Unit CamS3-5MP

<figure class="board-figure">
  <img src="../../docs/assets/platforms/cams3-5mp.webp" width="1000" height="750" alt="Illustration of the white M5Stack Unit CamS3-5MP with its blue 5MP badge and front camera lens" loading="lazy">
  <figcaption>Unit CamS3-5MP (illustration).</figcaption>
</figure>

This compact enclosed camera uses an ESP32-S3 and the PY260 image sensor. The sensor produces JPEG output directly, which reduces the work required of the processor for compressed image streaming.

- **Processor and memory:** Dual-core Xtensa LX7 up to 240 MHz, 512 KiB internal SRAM, 16 MiB flash and 8 MiB PSRAM.
- **Camera:** 5 MP sensor, up to 2592 × 1944 still images. Streaming resolution and frame rate depend on the firmware profile.
- **Connectivity and storage:** 2.4 GHz Wi-Fi, Bluetooth LE, microSD and USB access via the Grove connection and adapter.

The `m5stack-cams3-5mp` profile runs [Home Cam](home-cam.md#use-a-physical-camera). See the [physical CamS3 video and detector comparison](../../docs/camera-performance.md#quantized-nanodet-on-cams3) for measured frame rates and detection costs. Choose the 5 MP model with the PY260 sensor; the original CamS3 has a different camera.

[Unit CamS3-5MP hardware](https://docs.m5stack.com/en/unit/Unit_CamS3-5MP)

## Raspberry Pi Pico 2 W

<figure class="board-figure">
  <img src="../../docs/assets/platforms/pico-2-w.webp" width="700" height="468" alt="Green Raspberry Pi Pico 2 W board with GPIO pads, wireless shield and micro-USB connector" loading="lazy">
  <figcaption>Raspberry Pi Pico 2 W.</figcaption>
</figure>

A small development board with exposed GPIO, suitable for control, timing and external sensor projects. The RP2350 provides two ARM Cortex-M33 or two Hazard3 RISC-V cores; the NXRS NuttX profile uses the ARM cores.

- **Processor:** Dual-core Cortex-M33 at up to 150 MHz.
- **Memory:** 520 KiB on-chip SRAM and 4 MiB flash.
- **Peripherals:** 26 multifunction GPIO pins, PWM, programmable I/O (PIO), SPI, I²C and UART.
- **Connectivity:** 2.4 GHz Wi-Fi and Bluetooth through the CYW43439 radio.

Start with [Pico 2 W Blinky](blinky.md#pico-2-w) using `pico2w_blinky` and USB BOOTSEL loading. [Physical scheduler, messaging and timer tests](../../tests/rtos-characterization/PHYSICAL-RESULTS.md) have run on this board. The current Blinky image has linked successfully, with a visible hardware LED test still pending.

[Pico 2 W hardware and specifications](https://www.raspberrypi.com/products/raspberry-pi-pico-2/?variant=pico-2-w)

## Nordic nRF5340 DK

<figure class="board-figure">
  <img src="../../docs/assets/platforms/nrf5340-dk.webp" width="711" height="711" alt="Nordic nRF5340 development kit with pin headers, USB connectors, buttons and LEDs" loading="lazy">
  <figcaption>nRF5340 DK (PCA10095).</figcaption>
</figure>

The nRF5340 separates applications from networking on its two Cortex-M33 processors. Its development kit provides an integrated debugger, buttons, LEDs and headers for external sensors.

- **Application core:** Up to 128 MHz, 1 MiB flash and 512 KiB RAM.
- **Network core:** 64 MHz, 256 KiB flash and 64 KiB RAM.
- **Radio:** Bluetooth LE and IEEE 802.15.4.

NXRS has cross-built firmware and exercised [Renode tests](../../tests/nuttx-std/renode/README.md). The `nrf5340-dk` base profile and `nrf5340-dk-smartwatch` product profile are starting points. The [Smartwatch](smartwatch.md) and [Voice Wearable](voice-wearable.md) examples demonstrate wearable applications; their product peripherals need the corresponding device bindings and hardware connections. Physical radio, sensor integration and power use still need qualification.

[nRF5340 DK hardware](https://www.nordicsemi.com/Products/Development-hardware/nRF5340-DK)

## Nordic nRF52840 DK

<figure class="board-figure">
  <img src="../../docs/assets/platforms/nrf52840-dk.webp" width="442" height="212" alt="Nordic nRF52840 development kit with USB, pin headers, four buttons and four LEDs" loading="lazy">
  <figcaption>nRF52840 DK (PCA10056).</figcaption>
</figure>

A single-core, low-power wireless development board with an onboard debugger and general-purpose peripheral connections.

- **Processor:** Cortex-M4F at 64 MHz.
- **Memory:** 1 MiB flash and 256 KiB RAM.
- **Peripherals and radio:** GPIO, SPI, I²C, UART, USB, Bluetooth LE and IEEE 802.15.4.

The `nrf52840-dk` profile is a smaller-memory target for the [NuttX std and Renode qualification suite](../../tests/nuttx-std/renode/README.md), with cross-build and emulator evidence. Physical radio and power use still need qualification.

[nRF52840 DK hardware](https://www.nordicsemi.com/Products/Development-hardware/nRF52840-DK)

## Target configuration

Select the board, OS configuration, device bindings and resource budgets through profiles. Run `cargo nxrs platforms` to list target families, then [inspect a profile](profiles.md#inspect-a-profile-before-changing-it) before building. The desktop and emulated execution environments are also useful during development.

| Environment | Evidence and starting point |
| --- | --- |
| Linux, macOS, Windows | Host and portable contract tests. [First host program](getting-started.md). Check OS-specific capability availability. |
| ESP32-S3 QEMU, `esp32s3_qemu_mock` | Target build and emulated NuttX execution with modeled devices. [First firmware](firmware.md). |
| NuttX SIM and Renode | Native runtime or instruction-level qualification with emulated peripherals. [Device emulation](emulation.md). |
| Browser, `web` | [Emscripten thread qualification](../../docs/emulation.md#browser-threads) and interactive [product examples](examples.md). Native hardware HALs remain unbound for browser threading. |

QEMU qualification profiles are separate from board-family defaults. Browser threading uses a separate execution path from a stock `wasm32-unknown-unknown` build so blocking firmware entry points can run outside the browser UI thread.

<span id="available-components"></span>

## Completed validation

The [test index](../../tests/README.md) identifies host, ABI, emulator and hardware checks. [RTOS performance comparisons](design-tradeoffs.md) and the [Rust std footprint study](../../docs/rust-std-overhead.md) describe measured timing and resource costs. Qualify your actual workload and peripheral combination before deployment.

<span id="evaluate-nxrs-for-a-product"></span>

Use [Testing and troubleshooting](testing.md) and [Measure firmware resources](measure.md) to evaluate your own product.

## Ongoing work

The [repository issues](https://github.com/yongkyuns/nxrs/issues) track ongoing device support, component reuse, build integration and performance and memory evaluation.

[Board image credits and licenses](../../docs/assets/platforms/README.md).
