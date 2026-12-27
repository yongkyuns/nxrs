# Motion Tracker browser demo

The browser demo runs the production Motion Tracker in either single-core
WebAssembly NuttX SIM or two-core NuttX on patched ESP-EMU. The default
**Recorded drive (NuttX SIM, 35:48)** uses both IMU and GNSS HAL playback
sessions with native display, touch, settings and BLE device interfaces.
**Live sensor models (ESP32-S3)** uses modeled I²C IMUs and a UART UBX peer
under CPU instruction emulation.

Drag down from the top bar of the firmware display and tap **PAIR**. The
browser worker decodes the actual panel pixels into the QR-derived PSK,
connects via the simulated H4 controller, discovers the GATT service and
runs the Mbed TLS Wasm client. Open **MAP** to exchange recorded geographic
or illustrative mock tiles over the authenticated link. The **Playback speed** slider controls the SIM drive after pairing,
from real time (1×) through 100× or maximum available speed. Changing the
speed adjusts how long the host waits between simulation steps without
restarting the firmware or changing its virtual clock. The Paired Phone map
subscribes to compact fused-position frames at 10 Hz of device time and
plots them alongside raw GNSS fixes using the bundled NXM5 tile data.
Arrows show direction of travel. The device map uses the same selected
navigation estimate, falling back to a live GNSS fix. It breaks traces when their respective sources are unavailable
or timestamps are discontinuous, and retains a bounded history for the final
route overview. With `MAPBOX_PUBLIC_TOKEN` set during the website build, the
interactive Mapbox view follows the device, uses the documentation site’s
light or dark theme, and supports pan, zoom and route
overview. Zoom retains follow mode; panning pauses it. GitHub Pages receives the public token from its Actions secret at
packaging time. **Restart** creates a fresh firmware instance and peer.

With the live ESP32-S3 models selected, the firmware console accepts NSH
commands via UART0 while the separate tracker task runs. Both scenarios use
the shared native I²C/SPI fixture, native RAM-backed settings and browser
peer components. The worker-specific adapters carry UART and mailbox data.
`tracker-peer.mjs` owns the shared browser pairing and map behavior, and
`../nuttx-sim/ram-uart.mjs` supplies the generic RAM UART transport for SIM.
The central subscribes to GATT notifications and acknowledges encrypted byte
offsets through ATT writes. It uses the same Protobuf sensor batches and real
TLS session as the iPhone. The paired phone counter includes the number of raw
sensor readings received. The peer checks each source's sequence continuity.
Radio airtime, the phone OS and CoreS3 peripheral timing need their own
qualification.

Serve the generated directory through HTTPS or `127.0.0.1` for Web Crypto.
The two workloads run in browser workers and need no external relay. Website CI
checks both color schemes and the real Mapbox renderer with a controlled style,
including live theme changes, position following and offline recovery. The
published map uses the configured public token to load geographic tiles.

## Build the live ESP32-S3 models

Use the two-core build and ESP-EMU patch from the
[ESP-EMU pairing qualification](../esp32s3-preemption/README.md#motion-tracker-ble-pairing).
Build the demo image with `NXRS_TARGET_C_FLAGS=-DTRACKER_DEMO_AUTOSTART` and
`dashboard_init.c` so the tracker starts alongside NSH. The PSRAM-backed display model retains the native RGB565 pixels, including map tiles and antialiased text.
Use Emscripten, CMake and the Xtensa `nm` in `PATH`. The build verifies the
existing Mbed TLS 4.3.0 archive pin and the jsQR 1.4.0 npm archive pin. All
runtime dependencies are copied into the generated directory. [Mbed TLS 4.3.0](https://github.com/Mbed-TLS/mbedtls/tree/mbedtls-4.3.0) · [jsQR](https://github.com/cozmo/jsQR)

```sh
out=target/tracker-esp-emu
www=/path/to/esp-emu-1.2.0-wasm/www
curl -fL https://registry.npmjs.org/jsqr/-/jsqr-1.4.0.tgz -o "$out/jsqr-1.4.0.tgz"
bash tools/build-tracker-browser-demo.sh "$www" "$out/patched" \
  "$out/firmware/nuttx/nuttx" "$NXRS_TLS_ARCHIVE" "$out/jsqr-1.4.0.tgz" "$out/standalone"
node "$out/standalone/serve.mjs" "$out/standalone" 8785
```

Open `http://127.0.0.1:8785/`. Static hosting of the same directory also works.

## Verify the ESP32-S3 scenario in Chromium

With Node.js and Playwright installed, run:

```sh
node tests/browser/tracker-demo/verify.mjs "$out/standalone" "$out/standalone-chromium.json"
```

Pass a Chromium executable as the third argument to use an installed browser.
The test uses real pointer drags and clicks to switch dashboard tabs and start
pairing. It checks three advancing samples from both IMUs and GNSS with two
cores online, verifies that all four mock tiles fill the actual firmware display and sensor
summaries continue, then restarts and repeats the checks. The compact profile
uses the qualified BLE worker stack reservations; `ps` measured 816 of 2,296
usable bytes for BT HCI Tx and 880 of 2,808 for BT Conn Tx during a full map
exchange. The verifier checks their stack headroom. It also
checks a command and its response over NSH UART0 during live telemetry,
then corrupts a decoded key and verifies that pairing fails with zero samples.
The verifier serves local static assets with Node.js and rejects external
requests and WebSockets. It writes a JSON report and a screenshot after
pairing. The pairing key stays in the worker and emulated device memory.

The optional final `SITE_ARCHIVE` argument to the packager writes the generated
dependencies used by the [NXRS tutorial](../../../website/guide/motion-tracker.md).
To test a rendered site, pass its base path as the fourth argument to
`verify.mjs`, for example `/nxrs/`.

To test the published tutorial, pass the HTTPS site root instead of a
directory. Chromium loads the deployed firmware and assets directly.

```sh
node tests/browser/tracker-demo/verify.mjs https://yongkyuns.github.io/nxrs/ "$out/pages-chromium.json"
```


## Build the recorded drive

Use the [WebAssembly SIM toolchain and port](../nuttx-sim/README.md).
Prepare the full recording from the matching source dataset. The wrapper checks
that its hash matches the bundled map assets before building the firmware.

```sh
python3 tools/prepare-sensor-playback.py --source ~/Dev/imu_gnss_fusion

tests/browser/tracker-demo/sim/build.sh target/nuttx-wasm-tracker \
  target/playback/covered-parking-urban-drive-gnss-outage-001.toml

python3 -m http.server 8762 --bind 127.0.0.1 \
  --directory target/nuttx-wasm-tracker/site/demos/motion-tracker
```

Open `http://127.0.0.1:8762/`. The wrapper prepares the same runtime used by
the documentation site and creates `target/nuttx-wasm-tracker/sim-drive.tar.gz`.
After verification, replace the published
[SIM drive archive](../../../website/examples/motion-tracker/README.md)
with the generated archive.

With Python Playwright and Chromium installed, verify the complete run:

```sh
python3 tests/browser/tracker-demo/sim/verify.py \
  target/nuttx-wasm-tracker/site/demos/motion-tracker --repeat 3
```

The verifier drives pointer actions, pairing, speed changes, native SPI display,
map replies and Protobuf sensor counts. It checks NuttX task restart
and semaphore behavior and verifies 431,290 fusion inputs with zero queue drops
or continuity resets. The current tracker treats finite sensor-session
exhaustion as a fault, so the verifier expects exit status 1 after the full
recording finishes.

The earlier matched instruction emulator run took 9 min 42 s for the recording
with the full display, touch and BLE path active. The initial headless SIM
prototype completed it in 1.877 s median. Full SIM with all browser peripherals
active took 10.43 s median of three complete Chromium runs on the Mac
(10.36–10.52 s), with 88 map replies and 2,181–2,182 telemetry messages per
run. Each processed 431,290 fusion inputs and produced 25,089 fusion outputs
with zero continuity resets, queue drops or rejected measurements. These are host playback
throughput measurements.

Before the compact 10 Hz position stream, with fused-position export and the companion map active, three maximum-speed
runs took 10.51–10.76 s. In each run, 181 telemetry summaries included a valid
fused position while raw GNSS was unavailable. The runtime speed regression
checks rate changes against the firmware's IMU sequence and verifies full
sensor delivery after switching to maximum speed.

The compact position stream targets 10 Hz of firmware time and skips slots
if the shared BLE stream is backpressured. The recorded IMU period is 10.05 ms,
so estimator publications every ten samples drift relative to the 100 ms radio
slots. The browser measures sustained distinct position updates over 15 seconds
with the same 8 Hz floor and a 400 ms maximum gap between distinct epochs. On the Mac, the complete SIM run
with the fused device map and position stream processed all 431,290 fusion
inputs with zero continuity resets or sensor queue drops. Two real-time
measurement windows received 9.11 and 8.79 compact frames per second while
map transport was active. The last run exchanged 100 map replies and received
16,626 valid fused positions, including 1,563 during GNSS outages.

With Protobuf export enabled, the complete SIM run processed all 431,290
fusion inputs with zero continuity resets. The browser received 213,652
consecutive readings from each IMU after pairing and all 3,710 GNSS fixes,
along with 100 map replies and 10.06 position frames per second at 1×. The
35:48 drive completed in 21.39 seconds of host time, including the interactive
speed checks. The idle-task stack reclamation fix allows normal teardown at
recording EOF.
The two-core live demo uses the modeled 8 MiB PSRAM module for the same
capture, display and map workload. Chromium verified advancing Protobuf
samples and four rendered tiles on each of two boots. The native HCI and
connection transmit workers retained 1,488 and 1,984 bytes of stack headroom,
respectively. Full-packet writes in the NuttX H4 UART shim preserve frame
boundaries during concurrent tile traffic and sensor notifications.
