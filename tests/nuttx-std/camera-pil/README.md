# Home Cam processor-in-the-loop test

How does Home Cam behave when it sees the same scene on every run? The signed
CoreS3 qualification executable calls the production application's `run` entry
with a recorded raw camera source. The normal vector JPEG encoder, capture and
detection services, PICO model, Wi-Fi, TLS enrollment, media writer and gateway
run through their ordinary paths. The real camera driver and its DMA are
replaced at the raw-frame borrowing boundary. Physical camera timing has separate
qualification.

The source loads a bounded immutable frame bank into PSRAM at board startup.
The production camera codec borrows a slice directly from that bank on a 17 Hz
monotonic timeline. There is no replay DMA channel, worker, frame copy or
allocation in the acquisition path. If the consumer arrives late, the source
advances to the latest scheduled sample and counts superseded images. The frame
bank replaces the three ordinary camera DMA buffers and remains valid for the
entire boot. Its measured allocation is reported separately. The firmware
configuration uses the ordinary product settings, including the same PSRAM and
CPU clocks.

The flash loader stores its result for the application to report from task
context. Diagnostic lines use one nonblocking console descriptor with a 20 ms
record deadline. If a reader is absent, a record can be dropped or interrupted;
its next line starts cleanly. The replay and MCUboot trial continue without a
USB diagnostic consumer. This matters for Wi-Fi firmware updates because
blocking console output during startup can consume the inherited trial watchdog
deadline.

## Prepare the recordings

Use FFmpeg to resize the full video to the camera's 320×240 full-range YUYV422
format, preserving aspect ratio and padding if needed. The source cadence is
resampled to 17 FPS. Both public recordings are originally 10 FPS, so the
conversion repeats frames to exercise the target's camera budget. Download the
recordings locally. Source SHA-256, time range and manually reviewed labels are
in the two case manifests. The outdoor OpenCV clip contains people throughout
the full image. The indoor Intel clip includes an empty scene and a person
entering it. Frames 24–31 in the latter are excluded as transitions.

```sh
curl -fL https://raw.githubusercontent.com/opencv/opencv/dccfbceb94a896d0a78623850e31874bb040dcc6/samples/data/vtest.avi -o /path/to/vtest.avi
python3 tests/nuttx-std/camera-pil/prepare.py /path/to/vtest.avi \
  --start 50.5 --frames 50 --output /path/to/recording.bin
curl -fL https://raw.githubusercontent.com/intel-iot-devkit/sample-videos/57978890822836f2b4743852f04f62fc511757e4/one-by-one-person-detection.mp4 -o /path/to/entry.mp4
python3 tests/nuttx-std/camera-pil/prepare.py /path/to/entry.mp4 \
  --start 4.5 --frames 50 --output /path/to/entry.bin
```

The preparation tool writes a header, a frame-index table and unique packed
YUYV frames, bounded to a 5 MiB cache. It embeds a small luma marker containing
the unique image index once, before the recording is installed. The manifest
records source and output hashes. For a different video, supply its manifest's
source hash, crop (if used), start and frame count along with independently
reviewed frame-index label ranges.

The fixture loops the finite clip on a capture schedule independent of host or
gateway performance. The recording occupies the test-only flash range starting
at `0x500000` and ending before `0xf00000`, above the standard camera slots,
scratch and settings and below the maintenance volume. It is loaded one page at
a time into PSRAM at board startup. Each 50-frame clip uses 30 unique frames
(4,608,000 bytes). The original frame storage remains immutable throughout the
normal firmware path.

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

For a stack qualification, build with `--kconfig-enable SYSTEM_STACKMONITOR`
and run with `--check-stack`. The native monitor observes the TLS and detector
workers during the same recording. The check requires 15% free stack and warns
below 20%.

The runner measures source schedule and actual borrowed-frame cadence, encoded
and decoded FPS, the replay-to-host decode latency estimate, fresh PICO observations,
classification counts for independently labelled frames, per-core CPU use and
internal/user heap use, free space and largest blocks. It uses the decoded frame's SEI capture timestamp to select the scheduled sample
and checks the independent immutable image marker and exact sample time. It
scores observations whose exact observed application frame was also decoded.
Unmatched observations and transition frames
have their own counts. The latency estimate aligns the target monotonic
clock with the host via periodic USB resource samples. Serial delivery lag makes
the resulting age a lower-bound estimate, with the observed clock-offset spread
reported. Physical exposure and phone display latency require separate measurements.

The run fails on fewer than 10 decoded FPS, fewer than 16.5 scheduled source FPS, fewer
than 0.8 fresh observations/s, luma PSNR below 20 dB,
invalid/misordered picture identities, a capture-time/image-marker mismatch, or
missing accuracy/resource evidence for the enrolled label classes. The confusion
matrix describes presence classification on the labelled public clip. General
detection and localization accuracy require broader datasets. Real sensor,
driver and physical phone performance have separate qualification.

## CoreS3 qualification

Both 75-second runs used the signed two-core configuration at 240 MHz CPU,
120 MHz PSRAM and 40 MHz flash, 320×240 vector JPEG quality 81, PICO, WPA2,
production mutual TLS and the normal gateway's H.264 publication.

| Measurement | Resized outdoor scene | Resized indoor entry |
| --- | ---: | ---: |
| Scheduled source rate | 17.00 FPS | 17.00 FPS |
| Borrowed raw frames | 13.04 FPS | 15.35 FPS |
| Encoded video | 13.04 FPS | 15.39 FPS |
| Decoded video | 477 frames, 6.34 FPS | 749 frames, 9.97 FPS |
| Fresh PICO observations | 76, 1.01 Hz | 76, 1.01 Hz |
| Presence (TP / TN / FP / FN) | 45 / 0 / 0 / 0 | 26 / 37 / 0 / 0 |
| Unmatched / transition observations | 31 / 0 | 2 / 11 |
| Replay-to-decoder latency estimate | 378 ms median, 474 ms p95 | 254 ms median, 336 ms p95 |
| Invalid images, wrong identities, wrong sample times | 0 | 0 |
| Minimum luma PSNR | 36.17 dB | 41.59 dB |
| CPU 0 / CPU 1 busy | 92.8% / 96.8% | 91.3% / 95.5% |
| Fixed fixture cache | 4,608,008 B | 4,608,008 B |
| User heap free, including cache | 1,826,504 B | 1,826,424–1,826,520 B |
| Estimated product user heap use | 2,414,896 B | 2,414,880 B |
| Kernel heap free | 152,320 B | 152,320 B |
| User / kernel largest free block | 1,823,848 / 150,128 B | 1,823,752 / 150,128 B |

The estimates of product user heap use subtract the fixture cache and add back
three 153,600-byte production DMA buffers. Both heaps returned to their starting
free space and largest blocks stayed constant. USB clock-offset spreads were
16.1 and 20.4 ms. The indoor case was accurate on all 63 scored observations,
and the outdoor case detected all 45 scored positive observations. Broader
classification and localization accuracy require a larger labelled corpus.

Both runs fall below the strict 10 FPS decoded-video criterion. The same JPEG
encoder on the host produced average payloads of approximately 17.97 kB for the
outdoor clip and 10.37 kB for the indoor clip. The target decoded rate corresponds
to estimated JPEG payload delivery of 114 and 103 kB/s respectively. The larger
outdoor images increase encoder and streaming work. The stage counts show that
more samples are superseded during delivery than during encoding.

The actual signed product was also rebuilt with the original camera and profile.
Its 1,842,792-byte image is 63 bytes smaller than the previous signed product.
Static RAM and instruction SRAM text are unchanged, and flash text grew by 372
bytes. The physical PIL setup uses the same effective native product configuration.

## Cortex-M33 QEMU check

Before flashing the Pico 2 W, run the compact camera path on QEMU's MPS2 AN521
Cortex-M33 machine. A test-only native heap limit enforces the Pico's 520 KiB
SRAM extent because MPS2 normally exposes its full SRAM bank. The runner verifies
the effective heap size from NuttShell.
The fixture uses the same recorded-frame borrowing code, software JPEG encoder,
Home Cam `LiveCamera` and bounded HTTP stream service. Its peer reads the actual
JPEG multipart response over NuttX TCP loopback. The recording is immutable
firmware data in emulated flash. The test neither needs a physical camera nor
allocates a raw-frame bank in RAM.

Use the 160×120 recording preparation command in the Pico section, the normal
ARM GNU build tools, QEMU and the host requirements shown above.

```sh
bash tests/nuttx-std/camera-pil/qemu/build.sh /path/to/pico-recording.bin \
  --out /path/to/qemu-build
python3 tests/nuttx-std/camera-pil/qemu/run.py \
  --image /path/to/qemu-build/nuttx/nuttx \
  --recording /path/to/pico-recording.bin --output /path/to/qemu-results
```

The test boots NuttShell, runs the production capture and plaintext stream APIs,
requires at least 20 ordered frames and confirmed detection per stream,
with the two streams separated by network loss. Inference and video advance
independently, so the receiver continues until both conditions hold. The first
receiver observes retirement, capture continues offline, and a deterministic detector
error produces unavailable presence. The fixture also returns failures for
the next 15 inference calls to exercise recovery beyond the initial video
window. Reconnection must deliver fresh frames and confirmed presence
through the real detection worker and metadata encoder.
Both receivers join before the camera and detector stop. The host independently
decodes three images from each connection and matches both their capture
timestamps and embedded source markers, with a minimum 20 dB luma PSNR.
The earlier single-connection baseline passed three fresh QEMU boots, receiving
all 40 images in 2.302–2.304 seconds of emulated time. The minimum decoded luma PSNR was 40.09 dB, with all six identities
and timestamps correct and clean shutdown. The effective heap was 505,112 bytes,
with a 196,136-byte peak and 488,400 bytes free after shutdown. Free space
changed by 56 bytes, and the largest free block was unchanged at 485,960 bytes.

The earlier immediate-recovery case delivered 40 frames with 42 captures in 2.420 seconds
of emulated time. Three captures occurred while offline, the old peer closed,
and the reconnected peer observed confirmed detection. Peak heap use was
250,304 bytes; the joined shutdown retained 56 bytes and the largest free
block was unchanged. The runner checks the same independent JPEG oracle and
requires used heap and largest free block to return within 512 bytes of their
startup readings.
Three delayed-recovery runs delivered 20 and 30 frames in the two sessions
and completed in 3.007–3.009 seconds of guest time, with the same joined
heap result. The confirmed detection on the second session arrived after
the first 20 frames, exercising the independent completion conditions.



MPS2 AN521 is an ARMv8-M software-path proxy. It does not expose the RP2350 USB,
XIP controller, CYW43439 radio or a qualified TLS entropy provider. Its software
floating-point timing differs from the Pico's product configuration. Physical
boot, Wi-Fi, TLS and the full production commissioning path require the Pico
qualification below.

## Physical Pico 2 W camera loopback

Use the same compact fixture to isolate camera processing on the real RP2350
before enabling the radio and TLS. The `pico2w-camera-loopback` profile uses the
normal ARM hard-float Rust target, 160×120 recorded YUYV frames in XIP flash,
software JPEG and NuttX TCP loopback. The receiver and image checks are shared
with the QEMU test. Back up the board's complete flash before installing the
image, and verify the exact Pico serial in BOOTSEL as described below.

```sh
NXRS_PIL_RECORDING=/path/to/pico-recording.bin cargo nxrs build \
  --manifest-path tests/nuttx-std/camera-pil/qemu/Cargo.toml \
  --profile pico2w-camera-loopback --stack-size 32768 --priority 100 \
  --out /path/to/pico-loopback-build
python3 tests/nuttx-std/camera-pil/qemu/run.py \
  --port /dev/cu.usbmodem01 --recording /path/to/pico-recording.bin \
  --output /path/to/pico-loopback-results
```

Install the firmware's `nuttx/nuttx.bin` at flash base `0x10000000`, verify it,
and boot into USB NuttShell. The runner supplies the three-newline USB console
handshake and qualifies the complete loopback response.

Four physical runs completed, each delivering 40 frames and encoding 43 in
2.48–2.50 seconds (16.0–16.1 delivered FPS). Decoded image identities and capture
timestamps matched, with minimum luma PSNR 40.11 dB. The 503,200-byte heap
peaked at 199,560 bytes used. After the first run, free heap was 482,528 bytes
and the largest free block was 449,176 bytes. Both remained exactly constant
across the next three runs in the same boot. Radio, TLS, camera sensor DMA and
physical detection performance require their separate qualification.

## Pico 2 W qualification

The `pico2w-camera-pil` profile uses the same Home Cam runtime with 160×120
raw replay, 16 KiB JPEG buffers, a 32 KiB TLS worker stack and persistent NuttX
NVS settings. The four encoded-frame buffers therefore reserve 64 KiB. The raw
recording is borrowed from the RP2350's execute-in-place flash mapping and adds
no frame-bank allocation to SRAM. The profile selects software JPEG, WPA2 and
mutual TLS. The hardware entropy poll budget is one second per 192-bit block.
Physical reads of 32 and 128 bytes completed in 670 ms and 2.04 seconds,
respectively, with the RP2350's health checks enabled. The shorter 100 ms
budget fails before a conditioned block is ready. The profile uses the existing
single-core Pico radio configuration and has no detector or signed firmware
update controller.
A physical camera also requires a supported sensor binding and driver.

```sh
bash tests/nuttx-std/camera-pil/build.sh --profile pico2w-camera-pil --out /path/to/pico-build
python3 tests/nuttx-std/camera-pil/prepare.py /path/to/entry.mp4 \
  --start 4.5 --frames 50 --width 160 --height 120 --flash-offset 0x200000 \
  --output /path/to/pico-recording.bin
```

Use an ARM GNU toolchain with the matching hard-float `libm.a` and the normal
NXRS Pico build prerequisites. Check that the firmware ends before flash offset
`0x200000` and that the recording ends before `0x3f0000`. The final 64 KiB is
reserved for settings. Back up and verify the complete 4 MiB flash in BOOTSEL
before installing a test image. Use `run.py --nsh-start` with
`--labels tests/nuttx-std/camera-pil/pico2w-case.json` and the same gateway options
shown above. Restore and verify the original entire flash on completion.

### Physical streaming result

The normal `pico2w-camera-pil` firmware completed the full requested 75-second
WPA2 and mutual-TLS test through the production gateway. The qualification
requires a complete measurement window and rejects an early end of the stream.

| Measurement | Pico 2 W |
| --- | ---: |
| Decoded video | 1,302 frames in 75.05 s |
| Steady decoded video | 17.00 FPS |
| Scheduled / borrowed source rate | 17.00 / 17.00 FPS |
| Superseded inputs / missing decoded frame sequences | 0 / 0 |
| Invalid images or source identity / timestamp errors | 0 |
| Minimum luma PSNR | 39.89 dB |
| Replay-to-decoder latency estimate | 110.6 ms median, 120.0 ms p95 |
| Single-core CPU busy | 73.3% |
| Shared user/kernel heap used | 227,520 B |
| Shared user/kernel heap free | 221,072 B |
| Largest free block | 220,680 B |
| Raw fixture heap allocation / frame copy | 0 B / 0 |

The initial decoder backlog briefly increased the latency estimate to 1.59 s.
After the first five seconds, delivery matched the 17 Hz source. Both free heap
and largest free block remained constant throughout the sampled stream. The
flat Pico build has one shared heap, so the native user and kernel counters
describe the same memory. No detection model is selected for this profile.

The board initialization thread must accommodate NVS and radio bring-up before
USB NuttShell starts. The 2 KiB reservation was insufficient: the isolated NVS
probe used 2,388 bytes and the full profile used 2,396 bytes. The product profile
reserves 3,328 bytes for this temporary thread, giving 3,080 usable bytes and
more than 20% measured headroom. The flash configuration also keeps the
boot-selected EBh quad-read mode and divisor 3 when the ROM can restore it
exactly. This avoids the slow 03h serial-read mode after settings writes. The
full Pico image is 660,696 bytes, 112 bytes larger than the prior entropy-fixed
image. Firmware and XIP recording readback matched after the settings writes.
The original 4 MiB flash was restored and independently verified. See
[the native patch](../../../docs/upstream-patchsets.md) for the fallback and qualification.

For stack and flash diagnostics, optionally add the test-only
`qemu/board_stack.c` target source with `EXTRALINKCMDS=--wrap=board_late_initialize`
and `--kconfig-disable NSH_DISABLE_MW`. Use the ELF symbol addresses of
`pil_board_stack` and `pil_xip_state` to read the retained watermark and QMI
configuration from NuttShell. The ordinary profile builds without these probes.
