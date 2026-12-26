# Home Cam browser firmware assets

The [Home Cam tutorial](../../guide/home-cam.md) runs the existing camera PIL
qualification program on ESP32-S3 NuttX using
`esp32s3-qemu-camera-pil`. It borrows 160 × 120 YUYV input frames from the
embedded recording, encodes JPEGs with the camera HAL, and streams them over
actual TCP loopback. The preview command exports received JPEGs over UART.

The archive contains the verified firmware image, its manifest and licenses.
The site reuses the patched ESP-EMU JavaScript and Wasm from the
[IMU assets](../imu-demo/README.md), including the emulator license. The Home Cam archive contains its own NXRS and
NuttX notices.
The camera encoder is based in part on the work of the Independent JPEG Group. Its licenses
are included in the archive.

## Reproduce the image

From the NXRS checkout, use the ordinary ESP32-S3 NuttX tool environment.
The short preview clip is derived from the same pinned OpenCV sample used by
the [camera PIL qualification](../../../tests/nuttx-std/camera-pil/public-case.json).
The archive includes the OpenCV license and the manifest records the original
clip's hash, selected interval and prepared-frame hash. The preview keeps the
original pixels; camera identity qualification uses marked recordings.

```sh
out=target/home-cam-browser
inputs=target/home-cam-browser-inputs
mkdir -p "$inputs"
curl -fL https://raw.githubusercontent.com/opencv/opencv/dccfbceb94a896d0a78623850e31874bb040dcc6/samples/data/vtest.avi -o "$inputs/vtest.avi"
curl -fL https://raw.githubusercontent.com/opencv/opencv/dccfbceb94a896d0a78623850e31874bb040dcc6/LICENSE -o "$inputs/opencv-license.txt"
python3 tests/nuttx-std/camera-pil/prepare.py "$inputs/vtest.avi" \
  --start 50.5 --frames 20 --width 160 --height 120 --no-image-marker --output "$inputs/recording.bin"
NXRS_PIL_RECORDING="$PWD/$inputs/recording.bin" \
  cargo nxrs build --manifest-path tests/nuttx-std/camera-pil/qemu/Cargo.toml \
    --profile esp32s3-qemu-camera-pil --stack-size 32768 --priority 100 --out "$out"
python3 tests/browser/home-cam-demo/verify_native.py "$out" "${out}-native" \
  --recording "$inputs/recording.bin"
python3 tests/browser/home-cam-demo/package.py --build "$out" \
  --recording "$inputs/recording.bin" --results "${out}-native" \
  --opencv-license "$inputs/opencv-license.txt" \
  --archive website/examples/home-cam/assets.tar.gz
```

Verify the generated site and browser tests before publishing. The packager
checks each native run's firmware hash, validates that the raw recording is
embedded in the flash image, and records the source revision and emulator hash.
