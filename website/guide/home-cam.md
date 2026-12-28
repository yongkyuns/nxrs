# Home Cam in the browser

How can you test a camera application before connecting a camera? This example
runs Home Cam's capture, JPEG encoding and streaming components inside NuttX on
an emulated ESP32-S3. The camera input is a short recorded raw clip and the
receiver is a firmware task connected through the NuttX TCP loopback interface.
The browser displays JPEGs that the receiver actually obtained.

The example covers the camera-to-stream contract. Physical camera timing, Wi-Fi,
mutual TLS, inference and gateway publication have their own
[hardware qualification](../../tests/nuttx-std/camera-pil/README.md).

## Try the camera

1. Select JPEG quality **60** and choose **Run firmware**. Wait for the first
   image and watch the frame count advance to 40.
2. Run again at quality **81** and **95**. Compare the mean received frame size
   across the same short recording. A higher quality generally uses more bytes.
   Compare the images as well as the size.
3. Open **Firmware console** to see the NuttX boot, TCP connection, frame delivery
   report and camera shutdown. **Stop** ends the emulator immediately and lets
   you start a fresh run.

<!-- home-cam-demo -->

The clip repeats as capture progresses. The preview uses the complete recorded
image without the picture marker used in frame-identity qualification. The displayed mean measures received JPEG bytes, and each
sequence identifies a published image. Browser playback timing includes the
emulator and UART preview path, so use the native measurements for throughput.

## Follow the profile into the firmware

<figure class="architecture-art">
  <img class="theme-light" src="../../docs/assets/nxrs-home-cam-product.svg" alt="The profile supplies camera settings and native Kconfig. Home Cam composes a camera capture session and stream server. The browser fixture supplies recorded raw frames and a TCP loopback peer. On physical hardware the camera HAL uses the NuttX video driver and the TLS worker sends video over Wi-Fi.">
  <img class="theme-dark" src="../../docs/assets/nxrs-home-cam-product-dark.svg" alt="The profile supplies camera settings and native Kconfig. Home Cam composes a camera capture session and stream server. The browser fixture supplies recorded raw frames and a TCP loopback peer. On physical hardware the camera HAL uses the NuttX video driver and the TLS worker sends video over Wi-Fi.">
  <figcaption>The browser replay uses Home Cam's <code>LiveCamera</code> and the same reusable capture and stream implementation as the physical camera. The fixture supplies the raw source and the loopback viewer. The physical profile instead brings up the video interface and Wi-Fi, and the production entry creates the TLS output. <a href="../../docs/assets/nxrs-home-cam-product.svg">Open the system diagram</a>.</figcaption>
</figure>

The [ESP32-S3 qualification profile](../../tests/profiles/esp32s3-qemu-camera-pil.toml)
selects a small software JPEG camera configuration. These values determine the
camera HAL's generated stream budget.

```toml
[camera]
jpeg-encoding = "software"
width = 160
height = 120
jpeg-buffer-bytes = 16384

[kconfig.values]
NET = true
NET_IPv4 = true
NET_TCP = true
NET_LOOPBACK = true
```

The build combines the profile's settings with the native board defconfig,
runs `olddefconfig`, and checks the effective configuration. `NET_TCP` and
`NET_LOOPBACK` provide the actual socket path used by the sender and receiver.
The profile admits the mock camera capability, and the explicit
[qualification program](../../tests/nuttx-std/camera-pil/qemu/src/main.rs)
constructs its recorded source below `LiveCamera` at the camera HAL contract.

### Capture and encode

The [recorded source](../../tests/nuttx-std/camera-pil/src/replay.rs) implements
`camera::Camera`. It borrows an immutable YUYV frame on the source clock. The
[software JPEG adapter](../../hal/camera/src/software_jpeg.rs) converts it into a
JPEG while keeping the raw source frame accessible and preserving its timestamp.

```rust,ignore
let mut source = camera::encode_jpeg(Replay::new(recording()));
source.set_jpeg_quality(camera::JpegQuality::new(quality).unwrap()).unwrap();
```

The [application composition](../../app/home-cam/src/lib.rs) receives a camera
and a `std::net::TcpListener`. In the fixture the listener binds to loopback.
The normal capture session owns a history frame and capture staging storage.
The stream server owns the outgoing buffer. The fixture selects bounded storage
once at startup and polls the shared camera and stream path. The source can
skip superseded frames, and the server keeps delivery independent of the next
capture. When the receiver reaches 40 JPEGs, the fixture joins it and stops the
camera.

The [media-stream service](../../service/media-stream/src/runtime/server.rs) writes the
MJPEG response. The receiving task reads the HTTP frame headers, including the
sequence and capture timestamp, and the exact JPEG payload. It then sends a
preview record over the firmware console. The browser decodes that payload
into pixels. The JPEG encoding and HTTP delivery took place in NuttX.

### How capture, inference and streaming communicate

<figure class="architecture-art">
  <img class="theme-light" src="../../docs/assets/nxrs-home-cam-software.svg" alt="The production runtime polls the camera HAL and the connectivity service. LiveCamera offers the latest JPEG and detection metadata to a one-buffer handoff for an independent TLS output worker. The optional detection service offers one owned image to its worker, which calls the detector HAL and returns an observation to the detection session for policy and publication. The TLS worker drives the media-stream service and TLS HAL to deliver video and metadata to a gateway.">
  <img class="theme-dark" src="../../docs/assets/nxrs-home-cam-software-dark.svg" alt="The production runtime polls the camera HAL and the connectivity service. LiveCamera offers the latest JPEG and detection metadata to a one-buffer handoff for an independent TLS output worker. The optional detection service offers one owned image to its worker, which calls the detector HAL and returns an observation to the detection session for policy and publication. The TLS worker drives the media-stream service and TLS HAL to deliver video and metadata to a gateway.">
  <figcaption>On a physical camera, <code>LiveCamera</code> drives the capture session and transfers bounded copies to the independent output and inference workers. The browser fixture exercises the same capture and plain stream service through TCP loopback. <a href="../../docs/assets/nxrs-home-cam-software.svg">Open the software diagram</a>.</figcaption>
</figure>

The [Home Cam composition](../../app/home-cam/src/lib.rs) borrows the latest
frame from the camera HAL. Each frame carries a sequence and capture timestamp.
The two consumers have independent storage and progress requirements.

- The [TLS output worker](../../app/home-cam/src/tls.rs) gains ownership of a
  single copied JPEG and metadata when it is ready. Capture can continue while
  the current image is being sent. The worker drives the media-stream service using
  the TLS HAL over a TCP socket.
- The optional [detection session](../../service/person-detection/src/inference/session.rs)
  offers a bounded copy of a newly published image to a separate inference worker,
  which calls the detector HAL synchronously. The session applies freshness and
  confirmation policy to results and supplies observation metadata to the output.

The production app polls the connectivity service for network state. The demo's
plain `StreamOutput` runs the stream server on the caller's task using the
loopback listener; it requires neither the TLS output worker nor the inference
worker.

### Use a physical camera

The [Freenove WROOM camera baseline](../../platform/nuttx/esp32s3/wroom/profiles/esp32s3-camera.toml)
selects the camera sensor, native pin configuration and `/dev/video0`. The
[streaming profile](../../platform/nuttx/esp32s3/wroom/profiles/esp32s3-camera-stream.toml)
adds Wi-Fi and detection. NuttX's
video driver exposes format negotiation, buffer admission, and capture
completion through `VIDIOC_*` controls. The
[camera HAL provider](../../hal/camera/src/platform/nuttx/mod.rs) owns the file
handle, capture buffers and cleanup, while the native lower half owns the
sensor and DMA. The [product entry](../../app/home-cam/src/main.rs) opens the
profile-selected camera using `device::camera::primary_camera().open()`.

The [production runtime](../../app/home-cam/src/runtime.rs) creates
`LiveCamera::new_tls` after establishing connectivity. A gateway receives the
authenticated media and publishes video and detection observations through the
client delivery path.
Follow the [camera delivery architecture](../../docs/camera-detection-delivery.md)
for the identity of each frame and the [Home Cam setup](../../app/home-cam/README.md)
for signing, enrollment, trusted time and updates.

## Rebuild and verify

Install the [NuttX firmware tools](firmware.md) and FFmpeg, then follow the
[reproduction instructions](../examples/home-cam/README.md). Prepare the compact
recording and build the ESP32-S3 fixture from the checkout:

```sh
NXRS_PIL_RECORDING=/path/to/recording.bin \
  cargo nxrs build --manifest-path tests/nuttx-std/camera-pil/qemu/Cargo.toml \
    --profile esp32s3-qemu-camera-pil --stack-size 32768 --priority 100 \
    --out target/home-cam-browser
python3 tests/browser/home-cam-demo/verify_native.py \
  target/home-cam-browser target/home-cam-browser-native --recording /path/to/recording.bin
```

The native verifier boots the same flash image for all three quality choices,
requires 40 ordered JPEGs per run, compares the top eight image rows with the
raw recording, and checks the firmware's successful shutdown.
The browser test runs the published image, decodes the received JPEGs, compares
mean frame sizes and exercises stopping. The asset manifest records the firmware
revision and hashes. For physical results, see the recorded-video
[CoreS3 and Pico 2 W qualification](../../tests/nuttx-std/camera-pil/README.md).
