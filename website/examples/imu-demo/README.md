# Recorded IMU browser demo assets

The [interactive sensor tutorial](../../guide/sensor-bus.md) boots four
ESP32-S3 images from `assets.tar.gz` using the UART-repaired ESP-EMU 1.2.0
WebAssembly emulator. Each image runs the same `imu_qemu playback` command.
The plot displays actual HAL measurements received from the modeled FIFO.

The data is a 20-second segment (220–240 s) of the existing
[covered-parking urban drive](https://github.com/yongkyuns/imu_gnss_fusion/tree/9be33dfec980dbbaf318963bf9887f994bbef403/web/datasets/covered-parking-urban-drive-gnss-outage-001).
The generator verifies the pinned IMU file's hash, linearly resamples the six
SI measurement axes at 100 or 104 Hz, and quantizes them to the selected
sensor's native ±4 g and ±2000 dps counts. The small immutable table is linked
into flash. The model encodes the same chip-specific FIFO bytes as the regular
qualification test. No GNSS positions are embedded. The archive records the
firmware source revision, input and image hashes, rates and sample counts.

## Rebuild

Prepare the [ESP32-S3 host tools](../../../docs/emulation.md#nuttx-qemu-prepare-the-host-tools),
a checkout of `imu_gnss_fusion`, and the
[UART-repaired ESP-EMU package](../../../tests/browser/esp32s3-preemption/README.md#reproduce).
Run from the NXRS checkout in Bash, with the target environment active.

```sh
fixture=tests/nuttx-std/imu-qemu
physical=tests/nuttx-std/imu-qualification/overlays
recording=target/imu-browser-recording
builds=target/imu-browser-builds
fusion=../imu_gnss_fusion
python3 "$fixture/prepare_playback.py" --source "$fusion" --out "$recording"
source target/qemu-tools/environment.sh
for variant in bmi270-i2c bmi270-spi lsm6dso-i2c lsm6dso-spi; do
  sensor=${variant%-*}
  bus=${variant##*-}
  overlay=()
  case "$variant" in
    bmi270-spi) overlay=(--overlay "$physical/bmi270-spi.toml" --overlay "$fixture/spi.overlay.toml");;
    lsm6dso-i2c) overlay=(--overlay "$physical/lsm6dso.toml" --overlay "$fixture/lsm6dso.overlay.toml");;
    lsm6dso-spi) overlay=(--overlay "$physical/lsm6dso-spi.toml" --overlay "$fixture/lsm6dso-spi.overlay.toml");;
  esac
  out="$builds/$variant"
  cargo nxrs build --manifest-path "$fixture/Cargo.toml" \
    --target esp32s3_devkit_imu_qemu --features recorded-playback \
    --target-c-source "$fixture/imu_bus.c" \
    --target-c-source "$fixture/${sensor}_lower.c" \
    --target-c-source "$recording/${sensor}_recording.c" \
    --out "$out" "${overlay[@]}"
  python3 "$fixture/run.py" "$out" --sensor "$sensor" --bus "$bus"
done
```

Then package the four verified images and the stock ESP-EMU glue with the
UART-only patched Wasm module.

```sh
esp_pkg=/path/to/esp-emu-1.2.0-wasm/www/pkg
python3 "$fixture/package_demo.py" --builds "$builds" --recording "$recording" \
  --glue "$esp_pkg/esp_emu.js" --wasm target/esp-emu-s3-uart.wasm \
  --dataset-repo "$fusion" --archive website/examples/imu-demo/assets.tar.gz
```

The website build extracts only the admitted archive members, verifies the
image hashes, and copies the current [demo source](../../../tests/browser/imu-demo/).
The website browser regression runs the firmware playback for every choice.
