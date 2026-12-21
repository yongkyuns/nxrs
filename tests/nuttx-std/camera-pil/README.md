# Home Cam processor-in-the-loop test

How does the real CoreS3 camera pipeline behave when it sees the same scene on
every run? This test replaces the native camera endpoint with recorded packed
YUYV frames. Build the ordinary signed `home-cam` executable and select the
`cores3-camera-pil` qualification profile. The normal NuttX Rust camera
provider, vector JPEG encoder, capture and detection services, PICO model,
Wi-Fi, TLS enrollment and media writer run on the device. The ordinary Rust
gateway ingest, FFmpeg encoder, RTSP publisher and host decoder receive it.

The fixture supplies a virtual V4L2 ring with three user buffers. The existing
NuttX low-priority work queue fills the buffers on one 17 Hz monotonic timeline,
using a memory-to-memory GDMA channel with fixed internal descriptors. It waits
on a bounded completion deadline and retires the channel before releasing its
buffers. Dequeue transfers completed ownership without copying or waiting for
the next frame. Missing and overwritten frames advance the sequence and count
as superseded. The small luma marker carries the actual replay sequence through
JPEG and H.264. The physical GC0308, LCD_CAM interrupts, DMA rearm and native
V4L2 upper-half queue remain covered by the separate physical camera test.
The replay copy's mean and peak wall time include DMA completion and cache
maintenance.
The fixed recording cache belongs to the qualification device and has its own
memory measurement. The production profile adds no fixture memory.

## Prepare the recording

Use FFmpeg to convert a local video, optionally cropping a scene that contains
both clear and occupied time. The default public case is a three-second crop of
OpenCV's pedestrian test video. Download the clip locally (do not commit it).
The source SHA-256, crop and manually reviewed labels are in `public-case.json`.
Frames 20–25 are excluded from classification because the person is entering
the edge of the scene. The original recording is 10 FPS; conversion repeats
frames to exercise the 17 FPS camera budget.

```sh
curl -fL https://raw.githubusercontent.com/opencv/opencv/dccfbceb94a896d0a78623850e31874bb040dcc6/samples/data/vtest.avi -o /path/to/vtest.avi
python3 tests/nuttx-std/camera-pil/prepare.py /path/to/vtest.avi \
  --start 50.5 --frames 50 --crop 320:240:224:336 --output /path/to/recording.bin
```

The preparation tool writes a header, a frame-index table and the unique packed
YUYV frames, bounded to a 5 MiB cache. Its manifest records source and output
hashes. For a different video, supply its manifest's source hash, crop, start and
frame count along with independently reviewed frame-index label ranges.
The fixture loops the finite clip on a capture schedule independent of the
host or gateway's performance. The file occupies the test-only flash
range starting at `0x500000` and ending before `0xf00000`, above the standard
camera slots, scratch and settings and below the maintenance volume. It is
loaded one page at a time into a fixed, explicitly measured PSRAM cache during
board startup. The 50-frame public clip uses 30 unique frames (4,608,000 bytes)
and shifts the detector's one-second sampling phase on each loop. Caching the
recording removes the otherwise substantial flash-read load from steady replay.

## Build and run on CoreS3

Use the standard CoreS3 native toolchain and disposable qualification signing
inputs documented in [firmware updates](../../../docs/firmware-updates.md).

```sh
bash tests/nuttx-std/camera-pil/build.sh --out /path/to/pil-build
```

Build the matching MCUboot loader with `tools/build-mcuboot.py --platform
cores3-camera-pil`, and prepare a confirmed slot image with `tools/mcuboot_image.py
--platform cores3-camera-pil --confirm`, using the `nuttx/nuttx.hex` input.
The normal build output and loader public root must match. Verify the physical
board identity, back up and verify its full 16 MiB flash before installation.
Install the loader and initial confirmed application with empty secondary,
scratch and settings regions, and write the prepared fixture at `0x500000`.
Verify the written ranges. Restore the board's original flash after the test.

Install `tests/nuttx-std/camera-pil/requirements.txt` in the host test environment.
Build the normal gateway control, ingest and publisher
binaries and provide MediaMTX and FFmpeg. Only the ephemeral bootstrap listener
binds to the host's private LAN address. Publication and decode use loopback.
The ordinary USB commissioning handshake writes the temporary enrollment and
Wi-Fi record, then normal TLS handles the entire network path. Use a fresh
fixture settings region for each run.

```sh
python3 tests/nuttx-std/camera-pil/run.py \
  --reset --port /dev/cu.usbmodem101 --host-ip 192.168.1.20 \
  --wifi-file /path/to/wifi --recording /path/to/recording.bin \
  --labels tests/nuttx-std/camera-pil/public-case.json \
  --ingest /path/to/nxrs-camera-ingest --publisher /path/to/nxrs-rtsp-publisher \
  --control /path/to/nxrs-gateway-control --mediamtx /path/to/mediamtx \
  --ffmpeg /path/to/ffmpeg --seconds 75 --output /path/to/results
```

The runner measures completed raw frames and intentional supersedes, decoded
FPS, the replay-to-host decode latency estimate, unique fresh PICO observations,
classification counts for independently labelled frames, per-core CPU use and
internal/user heap use, free space and largest blocks. It requires a decoded
frame's own SEI identity and luma marker and scores observations whose exact
observed image was also decoded. Unmatched observations and transition frames
have their own counts. The latency estimate aligns the target monotonic
clock with the host via periodic USB resource samples. Serial delivery lag makes
the resulting age a lower-bound estimate, with the observed clock-offset spread
reported. Physical exposure and phone display latency require separate measurements.

The run fails on fewer than 10 decoded FPS, fewer than 16.5 source FPS, fewer
than 0.8 fresh observations/s, luma PSNR below 20 dB,
invalid/misordered picture identities, a capture timeline error exceeding one
source frame interval, or missing accuracy/resource evidence. The confusion
matrix describes presence classification on the labelled public clip. General
detection and localization accuracy require broader datasets. Real sensor,
driver and physical phone performance have separate qualification.

## CoreS3 qualification

The 75.09-second physical run used the two-core product configuration (240 MHz
CPU, 120 MHz PSRAM, 40 MHz flash), vector JPEG quality 81, 320×240 YUYV, PICO,
WPA2, production mutual TLS and the Rust gateway's H.264 publication. Its
recording SHA-256 was `e9f5e3e96521ca115317d9e04fb181ce6d0edbc9546ad300e63665e79b209d23`.

| Measurement | Result |
| --- | ---: |
| Raw capture completion rate | 17.00 FPS |
| Decoded video | 596 frames, 7.92 FPS |
| Source supersedes in the resource window | 6 |
| Fresh PICO observations | 76, 1.01 Hz |
| Presence classification | 32 TP, 4 TN, 23 FP, 0 FN (61.0% of 59 scored) |
| Unmatched / transition observations | 6 / 11 |
| Replay-to-decoder latency estimate | 340 ms median, 426 ms p95 |
| Capture timeline error | 5.5 ms p95, 11.2 ms maximum |
| Decoded identities / minimum luma PSNR | zero invalid or misordered, 31.94 dB |
| Per-core CPU use | 92.4% / 96.8% |
| Replay GDMA wall time | 19.6 ms mean, 38.2 ms peak |
| Fixture PSRAM allocation | 4,608,008 bytes |
| User heap free including playback cache | 1,365,328 bytes at both endpoints |
| Estimated product user heap use after subtracting cache | 2,415,272 bytes |
| Kernel heap free at both endpoints | 150,088 bytes |
| User / kernel largest free block | 1,363,336 / 147,928 bytes, constant |

Full-rate source delivery, fresh detection, frame identity and memory stability
were verified. The run fails the 10 FPS decoded-video criterion. CPU use includes
the replay DMA preparation and cache maintenance. The physical sensor path
does its own DMA. The test exposes a throughput bottleneck on this high-texture
scene and a PICO false-positive problem. The USB clock-offset sample spread was
50.5 ms, so the reported latency is approximate. The fixed test cache changes
heap occupancy. The adjusted product figures remove its measured allocation
only.
