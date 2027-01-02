# Platforms and qualification

<span id="current-status"></span>

NXRS uses several reference platforms to verify firmware portability across Xtensa and ARM processors, memory capacities and peripheral drivers. NXRS profiles select the NuttX board, hardware resources and device bindings for each firmware build.

The hardware specifications describe the available resources. The profile and qualification links identify the resources selected by firmware and the behavior verified on each target. Usable RAM and actual clock speeds depend on the build configuration.

## Freenove ESP32-S3 WROOM

<figure class="board-figure">
  <img src="../../docs/assets/platforms/freenove-esp32s3.webp" width="1000" height="800" alt="Freenove ESP32-S3-WROOM camera development board with two USB-C connectors and a camera ribbon socket" loading="lazy">
  <figcaption>Freenove camera development board.</figcaption>
</figure>

NXRS uses the Freenove ESP32-S3 WROOM for kernel, Rust std, camera and network qualification. The board exposes GPIO, a parallel camera interface and separate native USB and UART connections.

- **Processor:** Dual-core Xtensa LX7, up to 240 MHz.
- **Memory:** 512 KiB internal SRAM and 8 MiB PSRAM. The [signed camera profile](../../platform/nuttx/esp32s3/wroom/profiles/esp32s3-camera-stream-mcuboot.toml) uses the N16R8 configuration with 16 MiB flash.
- **Connectivity:** 2.4 GHz Wi-Fi, Bluetooth LE, GPIO, SPI, I²C and UART.

The [camera baseline profile](../../platform/nuttx/esp32s3/wroom/profiles/esp32s3-camera.toml) configures the OV3660 sensor, camera pin assignments and NuttX video driver used by [Home Cam](home-cam.md#use-a-physical-camera). Physical qualification covers [RTOS message delivery](../../docs/rtos-comparison.md#message-delivery-on-wroom) and [concurrent video and detection](../../docs/camera-performance.md#concurrent-video-and-detection-results). The [Blinky tutorial](blinky.md#6-run-the-same-image-on-wroom-1) uses `wroom_blinky`; QEMU execution has passed and physical LED observation remains pending.

[Board interfaces and pin assignments](https://docs.freenove.com/projects/fnk0085/en/latest/fnk0085/codes/C/Preface.html) · [ESP32-S3 module datasheet](https://www.espressif.com/sites/default/files/documentation/esp32-s3-wroom-1_wroom-1u_datasheet_en.pdf)

## M5Stack CoreS3

<figure class="board-figure board-figure--diagram">
  <a href="../../docs/assets/platforms/cores3.webp"><img src="../../docs/assets/platforms/cores3.webp" width="800" height="800" alt="M5Stack CoreS3 with its touchscreen and labeled front and rear interfaces, including the expansion base" loading="lazy"></a>
  <figcaption>CoreS3 with its expansion base. Select the image to inspect the labeled interfaces.</figcaption>
</figure>

The CoreS3 exercises concurrent sensor acquisition, display updates and wireless communication. Its ESP32-S3 connects to the onboard display, sensors, audio devices and power-management IC. The M-Bus expansion connector exposes additional peripheral buses.

- **Processor and memory:** Dual-core Xtensa LX7 up to 240 MHz, 512 KiB internal SRAM, 16 MiB flash and 8 MiB PSRAM.
- **Display:** 2-inch, 320 × 240 color touchscreen.
- **Peripherals:** BMI270 IMU, BMM150 magnetometer, camera, stereo microphones, speaker, microSD and battery management.
- **Connectivity:** 2.4 GHz Wi-Fi and Bluetooth LE.

The [Motion Tracker](motion-tracker.md) runs with the M135 GNSS module, which adds a u-blox NEO-M9N receiver and a second BMI270. The [dual-IMU profile](../../platform/nuttx/esp32s3/cores3/profiles/m5stack-cores3-dual-imu.toml) configures both sensors, GNSS UART, SPI display and BLE/Wi-Fi. See the [board setup and physical qualification](../../docs/m5stack-cores3.md). The [CoreS3 LED profile](blinky.md#cores3-physical-led) builds successfully; physical validation of the current charge-indicator binding remains pending.

[CoreS3 hardware](https://docs.m5stack.com/en/core/CoreS3) · [M135 GNSS module](https://docs.m5stack.com/en/module/Module_GNSS)

## M5Stack Unit CamS3-5MP

<figure class="board-figure">
  <img src="../../docs/assets/platforms/cams3-5mp.webp" width="1000" height="750" alt="Illustration of the white M5Stack Unit CamS3-5MP with its blue 5MP badge and front camera lens" loading="lazy">
  <figcaption>Unit CamS3-5MP (illustration).</figcaption>
</figure>

The CamS3-5MP provides a second ESP32-S3 camera target. The PY260 sensor generates JPEG frames in hardware. NXRS can therefore pass compressed frames through the camera HAL and streaming service without running a software JPEG encoder for each frame.

- **Processor and memory:** Dual-core Xtensa LX7 up to 240 MHz, 512 KiB internal SRAM, 16 MiB flash and 8 MiB PSRAM.
- **Camera:** 5 MP sensor, up to 2592 × 1944 still images. Streaming resolution and frame rate depend on the firmware profile.
- **Connectivity and storage:** 2.4 GHz Wi-Fi, Bluetooth LE, microSD and USB access via the Grove connection and adapter.

The `m5stack-cams3-5mp` profile selects the [PY260 driver](../../driver/py260/README.md) for [Home Cam](home-cam.md#use-a-physical-camera). [Physical video and detector measurements](../../docs/camera-performance.md#quantized-nanodet-on-cams3) characterize throughput and resource use. This profile requires the 5 MP hardware revision with the PY260 sensor.

[Unit CamS3-5MP hardware](https://docs.m5stack.com/en/unit/Unit_CamS3-5MP)

## Raspberry Pi Pico 2 W

<figure class="board-figure">
  <img src="../../docs/assets/platforms/pico-2-w.webp" width="700" height="468" alt="Green Raspberry Pi Pico 2 W board with GPIO pads, wireless shield and micro-USB connector" loading="lazy">
  <figcaption>Raspberry Pi Pico 2 W.</figcaption>
</figure>

The Pico 2 W provides an ARM target for the scheduler, messaging, timer and peripheral tests also used on ESP32-S3. The RP2350 can run in either Cortex-M33 or Hazard3 RISC-V mode. The NXRS NuttX profile uses Cortex-M33 with the hard-float Rust target.

- **Processor:** Dual-core Cortex-M33 at up to 150 MHz.
- **Memory:** 520 KiB on-chip SRAM and 4 MiB flash.
- **Peripherals:** 26 multifunction GPIO pins, PWM, programmable I/O (PIO), SPI, I²C and UART.
- **Connectivity:** 2.4 GHz Wi-Fi and Bluetooth through the CYW43439 radio.

[Physical scheduler, messaging and timer tests](../../tests/rtos-characterization/PHYSICAL-RESULTS.md) have run on this board. The CYW43439 radio controls the onboard LED through its own GPIO. The [Blinky tutorial](blinky.md#pico-2-w) exercises that native driver through the same Rust LED HAL, using `pico2w_blinky`. The image links successfully; physical LED observation remains pending.

[Pico 2 W datasheet](https://pip-assets.raspberrypi.com/categories/1088-raspberry-pi-pico-2-w/documents/RP-008304-DS-4-pico-2-w-datasheet.pdf)

## Nordic nRF5340 DK

<figure class="board-figure">
  <img src="../../docs/assets/platforms/nrf5340-dk.webp" width="711" height="711" alt="Nordic nRF5340 development kit with pin headers, USB connectors, buttons and LEDs" loading="lazy">
  <figcaption>nRF5340 DK (PCA10095).</figcaption>
</figure>

The nRF5340 has separate Cortex-M33 application and network processors. NXRS builds NuttX and Rust std for the application core. The development board provides a debugger, buttons, LEDs and connections for external peripherals.

- **Application core:** Up to 128 MHz, 1 MiB flash and 512 KiB RAM.
- **Network core:** 64 MHz, 256 KiB flash and 64 KiB RAM.
- **Radio:** Bluetooth LE and IEEE 802.15.4.

The `nrf5340-dk` base profile and `nrf5340-dk-smartwatch` profile have target-build and [Renode qualification](../../tests/nuttx-std/renode/README.md). The [Smartwatch](smartwatch.md) and [Voice Wearable](voice-wearable.md) applications require additional peripheral bindings. Physical radio operation, sensor integration and power use still need qualification.

[nRF5340 DK hardware reference](https://docs.nordicsemi.com/r/bundle/ug_nrf5340_dk/page/ug/dk/intro.html)

## Nordic nRF52840 DK

<figure class="board-figure">
  <img src="../../docs/assets/platforms/nrf52840-dk.webp" width="442" height="212" alt="Nordic nRF52840 development kit with USB, pin headers, four buttons and four LEDs" loading="lazy">
  <figcaption>nRF52840 DK (PCA10056).</figcaption>
</figure>

The nRF52840 extends qualification to a single Cortex-M4F core with less RAM than the nRF5340 application core. The development kit exposes the integrated radio, USB and peripheral interfaces and includes an onboard debugger.

- **Processor:** Cortex-M4F at 64 MHz.
- **Memory:** 1 MiB flash and 256 KiB RAM.
- **Peripherals and radio:** GPIO, SPI, I²C, UART, USB, Bluetooth LE and IEEE 802.15.4.

The `nrf52840-dk` profile exercises Rust std and native peripheral interfaces within that memory limit. The [NuttX std and Renode qualification suite](../../tests/nuttx-std/renode/README.md) establishes cross-build and emulator evidence. Physical radio operation and power use still need qualification.

[nRF52840 DK hardware reference](https://docs.nordicsemi.com/r/bundle/ug_nrf52840_dk/page/ug/dk/intro.html)

## Target configuration

Profiles define the board, OS configuration, device bindings and resource budgets. Run `cargo nxrs platforms` to list target families, and [inspect a profile](profiles.md#inspect-a-profile-before-changing-it) to see its resolved configuration. The following environments provide additional execution and test coverage.

| Environment | Execution and qualification |
| --- | --- |
| Linux, macOS, Windows | Host and portable contract tests. [First host program](getting-started.md). Check OS-specific capability availability. |
| ESP32-S3 QEMU, `esp32s3_qemu_mock` | Target build and emulated NuttX execution with modeled devices. [First firmware](firmware.md). |
| NuttX SIM and Renode | Native runtime or instruction-level qualification with emulated peripherals. [Device emulation](emulation.md). |
| Browser, `web` | [Emscripten thread qualification](../../docs/emulation.md#browser-threads) and interactive [application examples](examples.md). Native hardware HALs remain unbound for browser threading. |

QEMU qualification profiles are separate from board-family defaults. Browser threading uses a separate execution path from a stock `wasm32-unknown-unknown` build so blocking firmware entry points can run outside the browser UI thread.

<span id="available-components"></span>

## Completed validation

The [test index](../../tests/README.md) identifies host, ABI, emulator and hardware checks. [RTOS performance comparisons](design-tradeoffs.md) and the [Rust std footprint study](../../docs/rust-std-overhead.md) describe measured timing and resource costs. Qualify your actual workload and peripheral combination before deployment.

<span id="evaluate-nxrs-for-a-product"></span>

Use [Testing and troubleshooting](testing.md) and [Measure firmware resources](measure.md) to evaluate your own product.

## Ongoing work

The [repository issues](https://github.com/yongkyuns/nxrs/issues) track ongoing device support, component reuse, build integration and performance and memory evaluation.

[Board image credits and licenses](../../docs/assets/platforms/README.md).
