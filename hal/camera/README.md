# Camera HAL

Use `camera::capture::Session` for caller-polled capture with fixed frame history,
validated publication and explicit stop. Applications supply the buffers and
drive the session from their existing loop.

One `nxrs-camera` crate owns the camera contract, configured acquisition and
optional explicit replay. Read `src/lib.rs` for the public surface; the private
`src/platform/mod.rs` selects acquisition only, with no implementation bodies.

| API | Selection and behavior |
| --- | --- |
| `Device`, `Camera`, `Format`, `Capture`, errors | Always available; contract-only builds remain `no_std`. |
| `device::camera::primary_camera().open()` | Uses the camera binding in `NXRS_PLATFORM`. NuttX selects live capture; an explicit mock selects a scripted source. Unbound or unsupported live acquisition returns `Unsupported`. |
| `camera::open()` | Acquires the same configured object as named access, with the same ownership check. |
| `camera::replay::open(...)`, `camera::replay::ReplayCamera` | Enabled by the ordinary Cargo `replay` feature. Loads packed Gray8/RGB565/YUYV files through Rust `std`, independently of camera admission. Not a physical camera driver. |

For named access, enable the `camera` feature on `nxrs-device` and import
`camera::Device`. All configured names refer to one object; aliases add no owner
or capture buffer. A second open returns `Busy`. `stop()` stops capture but keeps
the acquired handle reserved for another start; dropping it releases ownership
after safe cleanup. If Drop cannot stop DMA safely, ownership and buffers remain
reserved until reboot.
Configured mock access follows the same open/drop ownership rule. Explicit
`MockCamera::new(...)` fixtures and replay remain separate test sources.

Replay has no default feature. Hardware-only and contract-only consumers do not
compile the file replay module. A consumer that needs replay declares it in its
ordinary Cargo dependency:

```toml
[dependencies]
nxrs-camera = { path = "../../hal/camera", features = ["replay"] }
```

This is a software-functionality choice, not an OS/provider feature. It requires
a target with Rust `std`; requesting it on a core-only target is not supported.
No OS whitelist or profile-derived cfg chooses the replay implementation.

The established root names `camera::replay(...)`, `camera::camera(...)` and
`camera::ReplayCamera` remain explicit compatibility aliases behind that same
feature. They are not backend-dependent exports. Prefer the `camera::replay`
namespace for new code. Scripted fixture exports require a mock profile. An
unbound profile selects the unavailable factory.

Native qualification in `tests/native` enables replay explicitly. Shared test
composition in `tests/camera-support`, services and the physical `home-cam`
product do not enable it. The core-only read-device adapter remains test-local
in `tests/nuttx/support`.

Desktop physical capture currently returns `Unsupported`; `camera::open()`
never silently becomes replay. Explicit replay also works without
`NXRS_PLATFORM`, or alongside an explicitly selected mock. Loading is bounded
setup work; polling is an in-memory copy with owner-clock retry deadlines.
Ordinary execution timekeeping continues to use `std::time`.

## Source and dependency boundaries

`src/api.rs` owns the portable contract and `camera::DeviceError`. Storage and
transport own separate error types. Camera does not depend on `hal/radio-types`,
which holds radio request identities and bounded payload storage.

`src/platform/mod.rs` maps the configured acquisition to one source module and
exports only the factory and deliberate mock fixture items. Factories and the
private unavailable type belong in those modules. `src/replay/` is shared Rust
behavior, not an acquisition backend or an unavailable stub. Host-injected
provider tests are wired separately in `src/test_support.rs`.

The NuttX provider owns its `File` and DMA buffers in Rust. Its private `close.c`
binding reports close errors that `File` destruction cannot return; Rust
consumes the descriptor before calling it. This organization change does not
alter capture, cancellation, buffer ownership or cleanup semantics.

## Target integration

The firmware builder selects and compiles `src/platform/nuttx/ffi/` helpers with configured
target headers. `v4l2.c` translates standard format, USERPTR queue and stream
ioctls; Rust uses ordinary `File` ownership. The legacy `tests/nuttx/c/camera.c` read-device
contract is used only by synthetic qualification. Camera-local `close.c` reports
consumptive close status. No native ioctl struct or errno crosses the scalar ABI.

The live adapter owns the profile-selected number of 64-byte-aligned DMA
buffers in a FIFO queue.
It validates buffer identity and length on dequeue. `Camera::poll_frame` copies
into caller storage and requeues the buffer; `Camera::poll_frame_ref` borrows
the dequeued buffer until the next mutable poll or successful stop. Both paths
normalize RGB565 byte order. A short destination retains the frame for retry.
Stop must quiesce DMA before storage is released; failures retain the storage.
Profiles select the buffer count and memory through `camera.dma-buffer-count`
and `camera.dma-buffer-memory`. The internal setting uses the kernel heap on
flat NuttX targets with a separate internal SRAM heap.

The CoreS3 profile uses three QVGA buffers in PSRAM (460,800 bytes) and the
ESP32-S3 raw capture lower half stages eight 3,840-byte nodes in internal SRAM
(30,720 bytes). A second GDMA channel moves completed nodes to PSRAM while
camera DMA continues writing the other slots. Neither channel needs a new
worker. A completed frame is published only after both DMA transfers finish. The third
buffer lets acquisition progress while the encoder retains an earlier image
and another image is ready.
A late or incomplete transfer invalidates the frame; restart and close retain
storage until the channels acknowledge stop. V4L2 prepares and synchronizes
external buffers in task context at queue and dequeue boundaries.

The software encoder prefers native packed YUYV and falls back to RGB565.
It reads JPEG blocks directly from the borrowed YUYV frame, preserving the
codec's chroma sampling and edge replication. At 320×240 with 4:2:0 sampling,
this removes 15,360 bytes of temporary MCU-row storage per encode. The
original pixels remain available through `Session::latest_source_frame`
with the JPEG sequence until the next mutable capture call. RGB565 uses
the row conversion path. Native JPEG cameras use the same capture and
detection contracts with compressed frame buffers.

The CoreS3 camera profile selects two 240 MHz cores, 120 MHz Quad PSRAM,
40 MHz flash, quality 81 JPEG and a one-second PICO sampling interval. The
ESP32-S3 vector instructions accelerate the two 8×8 numerical operations in
the bounded software encoder. Vector transposes arrange eight independent
1-D DCTs across the accumulator lanes for each pass. The fixed-point DCT
retains two fractional bits between passes, and quantization uses the
existing signed rounding and quality tables. The encoder skips groups of
zero AC coefficients without changing entropy codes. Both vector kernels
execute from instruction SRAM using the calling task and its existing
stack and block scratch space.
The NuttX context frame saves and restores the incoming task's coprocessor
enable mask along with its registers, including after migration.

On the physical CoreS3, mean isolated JPEG polling time is 36.67 ms,
compared with 44.39 ms before direct blocks and the two-pass vector update.
On-device numerical checks covered 128 DCT blocks and 16,448 quantization
cases, matching the corresponding fixed-point references exactly. Host
checks also compare packed-block and row-based JPEG bytes at quality 81 and
95, including padded image edges.

For staged raw capture, the ESP32-S3 lower half observes the physical rising
VSYNC edge through the GPIO interrupt independently of camera and GDMA reset.
The GC0308 asserts VSYNC throughout its active frame (approximately 49.2 ms of
its 50 ms period). A high pin level with HREF idle can therefore occur within
the same frame. The driver completes the last memory copy, publishes the
finished buffer and waits for an observed next edge before arming DMA. The
static GPIO callback is registered once, masked between sessions, and shares
the existing camera lock and frame state machine. Native JPEG continues to use
the LCD_CAM interrupt. Stream-off masks the active source and synchronizes with
an active callback before releasing DMA storage, including cross-core close.

An independent VSYNC and HREF diagnostic on the CoreS3 measured 1,208
physical frame edges and 838 completed raw frames in approximately 60 seconds.
All completed images contained exactly 240 HREF lines, with zero missed rearm
checks compared with 225 on the baseline driver. When all three buffers are
owned, capture pauses and resumes at a physical edge. This bounded backpressure
explains the difference between sensor cadence and completed frames.

The final physical CoreS3 fixture delivered 1,985 decoded authenticated TLS
images in 120.03 seconds (16.54 FPS), compared with 13.93 FPS in the previous
reviewed firmware. Capture averaged 16.95 FPS during steady streaming. Each
ten-second window delivered 162–169 images and ten fresh PICO observations.
The maximum source capture interval was 1.049 s and the maximum emitted
observation age was 763 ms. No corrupt frame, inference failure or transport
error occurred during the measurement. The original device image was restored
and verified after the test.

| Steady resource measurement | Observed value |
| --- | ---: |
| CPU 0 / CPU 1 busy | 88.1% / 95.4% |
| User heap free | 5,965,088–5,965,352 B |
| User heap largest free block | 5,962,760 B |
| Kernel heap free | 121,528 B |
| Kernel heap largest free block | 92,840 B |
| Capture stack used / reserved | 27,120 / 32,456 B |
| TLS stack used / reserved | 18,704 / 65,304 B |
| Detector stack used / reserved | 51,536 / 130,848 B |

Standalone raw and JPEG capture delivered 19.80 and 19.69 FPS in separate
five-second tests. The previous and current physical measurements use the
same profile, resolution, quality and detection budget. Live image content
varied between runs. The matched signed Home Cam product build passed and
its unpadded image is 1,842,515 bytes, down 32 bytes. Instruction SRAM text
increased by 1,496 bytes and static DRAM usage stayed at 107,204 bytes.

A driver-flagged corrupt frame is discarded and requeued without copying its
payload. `Camera::discarded_frames()` counts these events since the last successful
start (`None` means unmeasured). Invalid ownership/length metadata and failed
requeues still fault closed. This follows the recoverable
[V4L2 error-buffer contract](https://cdn.kernel.org/doc/html/latest/userspace-api/media/v4l/vidioc-qbuf.html).

The WROOM OV3660 supports 320×240 RGB565, and 320×240 or 640×480 JPEG. The adapter
reserves two raw-size DMA capacities (width × height × 2), even for compressed
JPEG: 307,200 B at QVGA or 1,228,800 B at VGA. The caller's destination is
additional. This is selected image storage, not fixed framework overhead; JPEG
reports its actual compressed length. See the physical fixtures below for what
has actually been qualified.

Raw-only sensors can select `camera.jpeg-encoding = "software"` in their
profile. The ESP32-S3 profile can select `software-vector` for the same
encoder with accelerated numerical operations. The NuttX provider uses the
selected encoder behind the same `Camera` interface. The encoder accepts YUYV or RGB565 directly and writes baseline JPEG to the
caller's bounded output buffer. Acquisition buffers are reserved at start;
the encoder also uses temporary MCU-row allocations per frame. A short output buffer retains the raw capture for retry. Native JPEG
profiles exclude this dependency. CoreS3 GC0308 frame capture and encrypted
stream delivery have been physically qualified; see the results above.

`Camera::set_jpeg_quality(JpegQuality::new(81)?)` requests quality before start;
the portable range is 1 (lowest) through 100 (highest), not a promise of equal
image quality across sensors. Unsupported providers return `Unsupported`, and
the live adapter rejects changes while open. An explicit request survives stop
and is reapplied on the next start. Leaving it unset preserves the sensor's
default. The OV3660 maps this range onto its 64 quantization settings; 81 keeps
its original scale-12 default. Higher quality usually produces larger frames.

Timestamps are owner-clock observation times,
not exposure times. Pending capture advertises a 5 ms retry; this is nonblocking
deadline-driven polling, not qualified interrupt wakeup.

## Verification

The camera workflow keeps the core/WASM isolation builds and provider ownership
tests, and additionally runs replay with no profile, a mock profile and the Linux
profile. The same replay tests cover size/format rejection, clock monotonicity,
capacity, deadlines, restart and the explicitly exported constructors.

Run without a hardware profile:

```sh
cargo test --locked -p nxrs-camera --features replay
# The fixture file must contain two 2x2 Gray8 frames: [7; 4] followed by [9; 4].
cargo run --locked -p nxrs-camera --features replay --example native_replay -- source.raw
```

See [physical qualification](../../tests/nuttx-std/camera/README.md) for build/run
instructions and the current hardware result. Host ownership tests use a
synthetic driver boundary; they do not establish physical capture. The hardware
fixture is not a Wi-Fi stream. See [streaming qualification](../../tests/nuttx-std/stream/README.md)
for the separate portable MJPEG composition and measured device results.
Native fault-injection tests cover capture-start failure ownership, queue
rollback and safe retry; ordinary streaming does not exercise every error path.
