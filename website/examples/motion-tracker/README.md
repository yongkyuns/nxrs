# Motion Tracker demo assets

`assets.tar.gz` supplies the generated files for the
[Motion Tracker tutorial](../../guide/motion-tracker.md). The site build
extracts a fixed set of assets and copies the current browser demo source.
It records the archive and firmware hashes in `build-report.json`.

The firmware was built with `esp32s3-esp-emu-tracker` and the H4 dashboard
startup, with `NXRS_TARGET_C_FLAGS=-DTRACKER_DEMO_AUTOSTART` to start the
tracker alongside NSH. The bundle records these inputs.

| Input | Revision or SHA-256 |
| --- | --- |
| NXRS application source revision | `fe325b54769d1cfc763e790aafbcb12564dbddfc` |
| NuttX | `4268617f28ad0ed7e900a081ea1b33c9347458b3` |
| NuttX Apps | `3c772ea35b9245972e18999828f7b533e6fc57cc` |
| Merged flash image | `f1b96eeb113c03f66ed7716c8dfbe80204dfed324dca5389c7a9a177753a7007` |
| Patched ESP-EMU 1.2.0 Wasm | `e135483ec20bee5794b6aaa6f242642dd17dedf6a9a7cd2f8532959c3c9ac39d` |
| Mbed TLS peer Wasm (Emscripten 4.0.22) | `37f54af2ade0678aa9d0f98e0ef759a76ded70cdd1f1da8a8e92e1d90ff752d5` |

Follow the [firmware and emulator build](../../../tests/browser/esp32s3-preemption/README.md#motion-tracker-ble-pairing)
and [browser package instructions](../../../tests/browser/tracker-demo/README.md).
Pass `website/examples/motion-tracker/assets.tar.gz` as the last argument to
`tools/build-tracker-browser-demo.sh` to refresh the assets. Verify the static
bundle and the generated site before publishing changes to the demo.

## Recorded drive assets

`recorded-drive.tar.gz` is loaded only when the recorded-drive option is
selected. It contains the complete playback image, its display symbols, map
responses for the route and the filtered OpenStreetMap data used to render them.
Its manifest records the original sample counts, timing, file hashes and
source revisions. The site build validates these hashes before publication.

The recorded image reserves a 150 KiB RGB565 framebuffer in emulated PSRAM.
The LCD fixture copies complete SPI pixel rows to it, and the browser converts
the finished frame to RGBA. This avoids per-pixel palette packing on the
emulated CPU while preserving the firmware's display and sensor timing.

Matched Chromium runs on Apple M6, with **Run as fast as possible** enabled,
measured 3.0× to 7.7× real time before the first GNSS fix and 2.4× to 5.2×
during the initial geographic map exchange. ESP-EMU execution accounted for
about 99% of wall time before the change. A fourfold larger emulation batch
made almost no difference. These rates vary with workload and browser host.

Prepare the complete recording following the
[playback instructions](../../../tools/sensor-playback.md) (no window), then
build with the recorded drive profile and its playback overlay.

```sh
NXRS_TARGET_C_FLAGS="-DTRACKER_DEMO_AUTOSTART -DTRACKER_DEMO_RECORDED" \
  cargo nxrs build --app motion-tracker --profile esp32s3-esp-emu-tracker-drive \
    --overlay target/playback/recording.toml \
    --target-c-source tests/nuttx-std/tracker-sim/devices.c \
    --target-c-source tests/nuttx-std/tracker-sim/dashboard_init.c \
    --out target/tracker-drive
```

Use `--output target/playback/recording.bin` when preparing the recording to
match the paths above. Extract the current archive to access its map query and
source data, or use the recorded query with an Overpass API endpoint to refresh
the map. The bundled extract is from OpenStreetMap contributors and is
available under [ODbL 1.0](https://www.openstreetmap.org/copyright).
The fixture packager uses Python and Pillow. It renders the map geometry into
NXM5 responses and verifies that the flash image contains the complete recording.

```sh
mkdir -p target/tracker-map-source
tar -xzf website/examples/motion-tracker/recorded-drive.tar.gz \
    -C target/tracker-map-source osm-data.json.gz map-query.txt
gzip -dc target/tracker-map-source/osm-data.json.gz > target/tracker-map-source/osm-data.json
python3 tests/browser/tracker-demo/prepare-drive.py \
    --recording target/playback/recording.bin \
    --build target/tracker-drive \
    --map-source target/tracker-map-source/osm-data.json \
    --query target/tracker-map-source/map-query.txt \
    --dataset-license /path/to/imu_gnss_fusion/LICENSE \
    --archive website/examples/motion-tracker/recorded-drive.tar.gz
```
