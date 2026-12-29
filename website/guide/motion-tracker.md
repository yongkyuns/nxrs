# Motion Tracker in the browser

How can a portable Rust application read two sensors, draw a dashboard and export measurements over a wireless connection? Try Motion Tracker without a CoreS3. The recorded drive runs the application on single-core NuttX SIM compiled to WebAssembly, so you can replay a long drive in seconds. The live sensor scenario boots two-core NuttX firmware for an ESP32-S3 module with modeled PSRAM. Both draw the actual 320 × 240 firmware dashboard with the shared UI renderer and antialiased fonts, and exchange sensor summaries and map tiles through an authenticated, simulated Bluetooth LE link.

Use the demo to follow the sensor, display and telemetry paths together, then see how the profile selects their underlying NuttX resources. The [device emulation guide](emulation.md) explains the differences between these execution environments. Physical sensors and radio behavior need separate board tests.

If you have the hardware, follow the [CoreS3 and M135 setup](../../docs/m5stack-cores3.md). That reference also links the iPhone pairing steps and the relay for live GNSS aiding.

## Try the tracker

1. Open **Start browser demo** and leave **Recorded drive (NuttX SIM, 35:48)**
   selected. Wait for **1 simulated core** and **Touchscreen ready**.
2. Drag down from the small bar at the top of the device display. Tap **IMU 2**.
   Drag down again and tap **GNSS** to switch plots.
3. Drag down again and tap **PAIR**. The firmware opens its pairing screen and
   generates a QR code. The **Paired Phone** reads that code and connects
   automatically.
4. Check **Paired over BLE** and watch the sample count advance. Expand
   **Sensor readings and map replies** to see both IMUs report **Live**.
   GNSS waits for the first recorded fix.
5. Drag down and tap **MAP**. The companion serves geographic tiles rendered
   from [OpenStreetMap](https://www.openstreetmap.org/copyright) road, park and
   water data along the recorded route. Move the **Playback speed** slider
   from 1× through 100× or select **Max**. You can change the speed as the
   firmware runs. The device clock preserves the original sensor timing.

The full recording contains 213,790 IMU measurements and 3,710 GNSS fixes.
Both IMU instances replay the same measured stream through their own sensor
sessions. GNSS initially waits 1:44 for its first fix, then has outages of
128 and 59 seconds. You can observe how the dashboard responds as GNSS goes
stale and recovers. The device's **MAP** view uses the qualified fused position
and falls back to live GNSS until fusion is ready. The Paired Phone receives
compact fused-position updates at a target of 10 Hz of device time and plots
them alongside raw GNSS fixes. Slow connections may skip updates. Arrows show direction of travel from consecutive positions.
Both maps use the same local geographic tiles.
A fused trace can continue while GNSS is unavailable if the estimator still
publishes a valid position. Gaps in either source end that trace segment, and
the completed map retains the reported positions for comparison. On the published
site, the interactive Mapbox view follows the fused position and matches the
documentation site’s light or dark theme. Zoom while following to keep the
position centered. Pan to pause following, re-enable **Follow device** to return to the current position,
or select **Show route** to see the recorded path. The bundled map remains
available offline or when Mapbox cannot load.
The single-core SIM environment accelerates this replay. The physical CoreS3
Motion Tracker profile selects two CPUs; the live sensor scenario also runs
two emulated CPUs.

For a short run with live device models, select **Live sensor models
(ESP32-S3)** under **Sensor data**. Wait for **2 emulated cores**, pair and open
**MAP**. Both IMUs and GNSS will report modeled measurements, and the map
shows illustrative tiles. Changing the sensor data selection boots the
other firmware image.

<!-- motion-tracker-demo -->

**Restart** boots fresh firmware and clears the browser connection. Close the
demo to stop the emulator.

### Use the NuttX shell

In **Live sensor models (ESP32-S3)**, open **Firmware console**, type `help` or `ps` in **NSH command**, then press
**Enter** or select **Send**. The output appears above the command field.
The demo starts the tracker as a separate NuttX task, so you can run shell
commands while the touchscreen and telemetry are active. The recorded SIM
drive runs its tracker entry directly and displays its firmware console output.

## What runs where

<figure class="architecture-art">
  <img class="theme-light" src="../../docs/assets/nxrs-motion-tracker-product.svg" alt="The resolved profile supplies Rust device bindings and NuttX configuration. Motion Tracker connects sensor streams, dashboard and communications to the IMU, GNSS, display, touch, BLE and TLS HALs. They open NuttX device resources backed by emulated sensor, display and radio models.">
  <img class="theme-dark" src="../../docs/assets/nxrs-motion-tracker-product-dark.svg" alt="The resolved profile supplies Rust device bindings and NuttX configuration. Motion Tracker connects sensor streams, dashboard and communications to the IMU, GNSS, display, touch, BLE and TLS HALs. They open NuttX device resources backed by emulated sensor, display and radio models.">
  <figcaption>The quick ESP32-S3 profile selects the resources for the same portable application. The application keeps sensor acquisition handles, the UI reads normalized observations, and communications owns export and pairing. The native drivers and the emulated devices run beneath those interfaces. <a href="../../docs/assets/nxrs-motion-tracker-product.svg">Open the system diagram</a>.</figcaption>
</figure>

### How samples move between components

<figure class="architecture-art">
  <img class="theme-light" src="../../docs/assets/nxrs-motion-tracker-software.svg" alt="IMU and GNSS HAL acquisition tasks deliver typed events directly to their services. Injected endpoints publish latest observations, offer fusion events to a bounded inbox and record measurements in an ordered capture pool. The app reads the dashboard state and handles faults, clock and touch events. A dedicated communications worker drains captured data and exchanges map requests and replies using the connectivity service and BLE and TLS HALs.">
  <img class="theme-dark" src="../../docs/assets/nxrs-motion-tracker-software-dark.svg" alt="IMU and GNSS HAL acquisition tasks deliver typed events directly to their services. Injected endpoints publish latest observations, offer fusion events to a bounded inbox and record measurements in an ordered capture pool. The app reads the dashboard state and handles faults, clock and touch events. A dedicated communications worker drains captured data and exchanges map requests and replies using the connectivity service and BLE and TLS HALs.">
  <figcaption>Each path has an explicit owner and bounded delivery. The acquisition workers feed both the dashboard and the independent consumers directly. <a href="../../docs/assets/nxrs-motion-tracker-software.svg">Open the software diagram</a>.</figcaption>
</figure>

The [sensor wiring](../../app/motion-tracker/src/sensors.rs) connects callbacks
on the HAL acquisition tasks to three reusable service paths.

| Data contract | Delivery and consumer |
| --- | --- |
| Latest observations | [Navigation observations](../../service/navigation/src/observations.rs) retains current readings for the dashboard and communications. |
| IMU and GNSS events | [Navigation fusion](../../service/navigation/src/fusion.rs) accepts events through a bounded inbox and computes estimates on one worker. |
| Ordered measurements | [Telemetry capture](../../service/navigation/src/telemetry/export.rs) reserves a bounded pool when full-rate export is admitted. The communications worker drains it when exporting, with explicit loss and fault reporting. |

The [application runtime](../../app/motion-tracker/src/runtime.rs) waits on its
32-slot inbox for touch, link changes, sensor faults and clock samples. Raw
measurements go directly to their consumers. Pairing and stop requests update
retained communications state and wake the
[communications worker](../../app/motion-tracker/src/communications.rs), which
uses the connectivity service and the BLE and TLS HALs for the browser path.
With suitable physical profiles, the same communications owner can also manage
Wi-Fi or Cat-M connectivity and GNSS aiding. The app coordinates the lifecycle
of these owners and joins their workers at shutdown.

### Sensor and diagnostic streams

For direct live delivery on the physical CoreS3, Motion Tracker sends ordered
sensor measurements and system logs through its communications worker. Sensor acquisition tasks deliver
typed observations with sequence numbers and timestamps. The BLE capture pool
reserves up to 44 KiB of requested heap, including pool control storage. With
two 100 Hz IMUs, 2 Hz GNSS and temperature logging, CoreS3 reserves 992 capture
slots. Latest observations provide the low-rate summaries. The navigation
module encodes full-rate BLE export as Protobuf sensor batches and dashboard
and collector summaries as JSON.

Tasks format diagnostic text locally through `log` and `libc::syslog()`.
NuttX stores it in a 4,096-byte RAMLOG ring. The communications worker reads
admitted log chunks and encodes them using the logging service's separate
Protobuf schema.

<figure class="architecture-art architecture-art--compact" id="tracker-telemetry-flow">
  <picture>
    <source media="(prefers-color-scheme: dark) and (max-width: 600px)" srcset="../../docs/assets/nxrs-motion-tracker-telemetry-mobile-dark.svg">
    <source media="(prefers-color-scheme: dark)" srcset="../../docs/assets/nxrs-motion-tracker-telemetry-dark.svg">
    <source media="(max-width: 600px)" srcset="../../docs/assets/nxrs-motion-tracker-telemetry-mobile.svg">
    <img src="../../docs/assets/nxrs-motion-tracker-telemetry.svg" alt="Typed sensor samples and native diagnostic bytes have independent storage paths. The same communications worker encodes both and admits logs after sensor work to an authenticated BLE peer or TLS collector." loading="lazy">
  </picture>
  <figcaption>Protobuf log streaming on CoreS3 shares the existing communications worker and transport. <a href="../../docs/assets/nxrs-motion-tracker-telemetry.svg">Open the telemetry diagram</a>.</figcaption>
</figure>

The worker services sensor batches and due summaries before offering logs. It
reads up to 96 bytes only after admission succeeds, at most ten times per second.
The framed Protobuf record occupies at most 113 bytes, and the current allowance
carries up to 960 raw log bytes per second. BLE peers negotiate this format and
compatible TLS collectors opt in. Each chunk goes to one eligible peer. An
in-flight log frame can delay a newly ready sensor batch until the frame finishes
or its stream is retired. Congestion can overwrite older logs in RAMLOG. The physical radio latency of direct BLE diagnostic streaming remains unmeasured.

See [Motion Tracker system logs](../../app/motion-tracker/README.md#system-logs-through-telemetry),
[the sensor export and log wire contracts](../../service/navigation/README.md#diagnostic-byte-stream),
and [system logging](../../os/docs/syslog.md) for detailed limits and peer behavior.

On the default CoreS3 profile, an available SD card also supports persistent
logging. The full-rate gateway mode shares bounded delivery between Protobuf
measurements and native system logs. An optional storage worker owns the rotating
journal and hands synchronized batches to the same communications owner. See
[Logging and telemetry](logging-telemetry.md) for composition, retention and
acknowledged upload after reconnect.

### Follow the profile

The quick [browser qualification profile](../../tests/profiles/esp32s3-esp-emu-tracker.toml)
inherits the [modeled devices](../../tests/profiles/esp32s3-qemu-tracker-devices.toml)
and [H4 dashboard configuration](../../tests/profiles/esp32s3-qemu-tracker-dashboard.toml).
The DevKit proxy uses the same [CoreS3 sensor wiring and device declarations](../../platform/nuttx/esp32s3/cores3/profiles/gnss-imu.overlay.toml) and [dual-IMU and battery settings](../../platform/nuttx/esp32s3/cores3/profiles/dual-imu-battery.overlay.toml). A [fixture overlay](../../tests/nuttx-std/tracker-sim/devkit-bus.overlay.toml) changes the bus to the modeled lower half and the GNSS peer baud rate. The two BMI270 devices retain separate addresses and the physical board’s named aliases.

```toml
[resources.sensor_bus]
binding = "qemu_i2c"
frequency = 400000

[devices.onboard]
compatible = "bosch,bmi270"
bus = "sensor_bus"
address = 0x69
wake = { kind = "periodic" }

[devices.imu]
compatible = "bosch,bmi270"
bus = "sensor_bus"
address = 0x68
wake = { kind = "periodic" }

[aliases]
imu = "onboard"
imu_secondary = "imu"
```

The [BSP mapping](../../platform/nuttx/esp32s3/wroom/resources/esp32s3-devkit.toml) translates
`qemu_i2c` to `/dev/i2c0` and native `CONFIG_I2C_DRIVER`. The UART binding
selects `/dev/ttyS1` for GNSS, and the dashboard profile enables the
`CONFIG_BLUETOOTH_UART_SHIM` H4 controller on UART2. The profile also selects
`/dev/input0` and `/dev/spi2` for touch and display. The build combines these
requirements with the board defconfig and validates the resolved `.config`.

In the current [application runtime](../../app/motion-tracker/src/runtime.rs),
Rust code opens the same logical devices regardless of the board wiring.

```rust,ignore
let primary = device::imu();
let secondary = device::imu::secondary();
```

The sensor composition opens these references through the IMU HAL, wiring the
portable endpoints shown above.

On the [physical CoreS3 profile](../../platform/nuttx/esp32s3/cores3/profiles/m5stack-cores3-dual-imu.toml),
the default and secondary logical devices still select addresses `0x69` and `0x68`.
The [board baseline](../../platform/nuttx/esp32s3/cores3/profile.toml) selects the actual I²C0
controller and its SDA/SCL pins. The NuttX BSP initializes the hardware and
registers the endpoint. The browser fixture uses a modeled `i2c_master_s` lower
half, and the BLE connection uses UART2 rather than the physical radio.
The [IMU bus tutorial](sensor-bus.md) follows each I²C transaction in detail.

### Build an ESP32-S3 image

The [Motion Tracker application](../../app/motion-tracker/) is ordinary Rust.
It uses NXRS capability HALs and the Rust standard library built for
`xtensa-esp32s3-nuttx`. The
[qualification profile](../../tests/profiles/esp32s3-esp-emu-tracker.toml)
selects two emulated cores and the NuttX device bindings. The
[startup fixture](../../tests/nuttx-std/tracker-sim/dashboard_init.c) registers
modeled board resources and attaches the NuttX H4 lower half to `/dev/ttyS2`.
For the interactive image, it launches the tracker before entering NuttShell.
The result is a merged ESP32-S3 flash image containing the application,
NuttX and board setup. The published image retains its [recorded source revision](../examples/motion-tracker/README.md).
See [Building for NuttX](firmware.md).

From the NXRS checkout, use the existing ESP32-S3 build and supply the two
qualification sources that register the modeled devices and start the dashboard.

```sh
NXRS_TARGET_C_FLAGS=-DTRACKER_DEMO_AUTOSTART \
  cargo nxrs build motion_tracker-esp32s3_esp_emu_tracker \
    --target-c-source tests/nuttx-std/tracker-sim/devices.c \
    --target-c-source tests/nuttx-std/tracker-sim/dashboard_init.c \
    --out target/tracker-browser
```

The build directory contains `resolved-profile.json`, `provider-selection.json`
and `nuttx/.config`. Compare the device names and aliases in the resolved profile
with the native configuration. The flash image is `nuttx/nuttx.merged.bin`.

ESP-EMU itself is compiled to WebAssembly. It loads the flash image and
executes the Xtensa instructions and ROM boot path. NuttX starts CPU 1 and
owns scheduling, timers, interrupts, threads, and device access. The
browser worker advances the emulated machine in bounded batches and yields
between them so it can service the peripherals and post frames to the page.
The two active CPUs belong to the emulated ESP32-S3. The separate
[preemption witness](../../tests/browser/esp32s3-preemption/README.md)
checks timer and inter-core interruption of a non-yielding firmware task.

### Run the recorded drive in NuttX SIM

The [WebAssembly SIM qualification profile](../../tests/profiles/nuttx-wasm-tracker-qualification.toml)
selects the NuttX capabilities for the recorded drive. A
[playback overlay](../../tools/sensor-playback.md) supplies the original
measurement sequence through the IMU and GNSS HAL session contracts. The same
application, Rust standard library and NuttX kernel run in a browser worker.
NuttX advances its virtual clock at idle, allowing the recording to progress
rapidly while retaining the sample timing. The driver path still uses the native
I²C, SPI, touch and settings interfaces. The Bluetooth host exchanges H4 packets
through a native RAM UART.

The [SIM build and verification](../../tests/browser/tracker-demo/README.md#build-the-recorded-drive)
describe the experimental WebAssembly target. The qualification processed
431,290 fusion inputs and reported zero continuity resets or queue drops. CPU-specific instructions, multicore preemption and
physical device timing require the corresponding QEMU or board test.

### Move a contact through NuttX

The canvas scales browser pointer coordinates to the firmware's 320 × 240 display.
Pointer capture keeps a drag attached to the canvas when the pointer leaves
its edge. The worker queues press, move and release states, coalesces pending
moves and waits for the firmware's polling counter before advancing to the next
state. This gives the firmware a chance to observe a quick click as a press and
a release. [Pointer Events](https://www.w3.org/TR/pointerevents3/#pointer-capture)

The ESP-EMU patch writes one aligned word to the address of the touch fixture
symbol from the firmware ELF. NuttX SIM exposes the same mailbox through
its WebAssembly memory. The [FT6336 board model](../../tests/nuttx-std/tracker-sim/devices.c)
reports that contact through its I²C register response. NuttX's FT5x06 driver
polls the model and the touch HAL delivers the event to the Rust tracker.
The tracker recognizes the gesture, selects the tab, and redraws over its
SPI display path. The worker reads a completed RGB565 panel frame from emulated
RAM and copies it to the browser canvas. The tab bar, plots and QR are all
rendered by the firmware.

### Pair and exchange data

Tapping **PAIR** tells the firmware to advertise its GATT service and draw a QR
with a fresh pre-shared key. In both execution environments, the simulated
entropy source uses Web Crypto through the selected backend. The browser worker decodes the firmware's actual
pixels, discovers the tracker notification and write characteristics,
then starts a TLS 1.2 PSK session with a Mbed TLS WebAssembly client.
The [browser package](../../tests/browser/tracker-demo/README.md) documents
the third-party inputs.

The worker's controller and central exchange HCI H4 packets with the NuttX
Bluetooth host through emulated UART2 in the quick demo or the RAM UART in
the recorded drive. The ESP32-S3 interrupt matrix handles the quick demo
UART interrupts. The GATT characteristics carry encrypted TLS
records. The browser and iPhone clients prefer notification-based Protobuf
export, using the [shared sensor schema](../../service/navigation/README.md#protobuf-sensor-export).
The central acknowledges received ciphertext offsets, and the peer checks
consecutive sequences for each source. The sensor-reading counter advances
with the decoded samples after TLS authentication. Radio airtime and the
phone OS Bluetooth stack are outside this browser model.

When the MAP tab requests a tile, its coordinates arrive in an authenticated
sensor summary. The [browser tile fixture](../../tests/browser/tracker-demo/map-tile.mjs)
constructs an offline illustrative tile using the shared
[map response format](../../shared/map/src/wire.rs). The companion sends it
through the same TLS session and GATT write characteristic. The firmware
receives, validates and displays the tile. The companion's map reply counter
records completed writes. In the recorded drive the same companion sends
pre-rendered map tiles using that wire format. The map tiles and full recording
are available locally in the site bundle.

### Connect the sensor models

| Firmware path | Quick ESP32-S3 demo | Recorded NuttX SIM drive |
| --- | --- | --- |
| Console | NSH UART0 input and serial output | Firmware console output |
| IMU | I²C fixture models two BMI270s with opposite X readings | Two HAL playback sessions |
| GNSS | UART1 peer answers configuration commands and sends UBX fixes | HAL playback session with recorded fixes and gaps |
| Battery, touch and display | I²C AXP2101 and FT6336 models, SPI LCD model | Same native device models |
| BLE | Emulated UART2 H4 controller | RAM UART H4 controller, same browser peer |
| Settings | RAM-backed settings device | RAM-backed settings device |

On a physical CoreS3, the [hardware profile](../../docs/m5stack-cores3.md)
builds the same Rust application and Xtensa target with its own board and
device bindings. The browser demo qualifies firmware behavior with modeled
devices. Physical radio, electrical timing and flash retention require
on-board tests.

## Rebuild and verify

For the quick demo, follow the [firmware and emulator instructions](../../tests/browser/esp32s3-preemption/README.md#motion-tracker-ble-pairing)
to build the image and patch ESP-EMU. The
[browser packager](../../tools/build-tracker-browser-demo.sh) cross-compiles
the browser TLS client and stages the firmware, emulator and local scripts.
For the recorded drive, use the [SIM build](../../tests/browser/tracker-demo/README.md#build-the-recorded-drive)
with the matching playback overlay. The [website build](../README.md) serves
the assets at the same origin and loads them when the demo opens. The browser
needs a secure origin such as HTTPS or loopback.
[Web Cryptography API](https://w3c.github.io/webcrypto/)

The quick demo [Chromium verifier](../../tests/browser/tracker-demo/verify.mjs) drives
real pointer actions. It checks the firmware-rendered selection indicators,
initiates pairing from the firmware, and requires advancing authenticated IMU
and GNSS samples with both cores active. It checks that a requested mock map
tile reaches the firmware display and telemetry advances afterward. It also submits an NSH command while
telemetry is live and checks the firmware's reply. It repeats the flow after
restarting the firmware and verifies that a corrupted QR key yields zero samples. The
verification uses Chromium and a Node static server. The [SIM verifier](../../tests/browser/tracker-demo/sim/verify.py) exercises real pointer actions, pairing, playback speed changes, map exchange, native display output and complete recorded sensor counts. Both browser workloads use the local firmware and map assets without an external relay.
