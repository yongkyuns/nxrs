# Detector capability

The detector HAL owns the common Rust interface and its implementations. The
camera app and detection service do not import SDK types, select platforms or
change their algorithms for a model. The root platform tree supplies bindings:
`linux`, `macos` or `windows` for host profiles and `nuttx` for ESP32-S3.

```rust,ignore
use detector::{Config, Detector, Image};

let mut detector = detector::open(Config {
    require_localization: true,
    ..Config::default()
})?;
let capabilities = detector.capabilities();
let result = detector.detect(Image::jpeg(&jpeg, width, height))?;
println!("person score: {}", result.person_score.permille());
for person in result.objects.iter() {
    // Bounds use 0..=1000 coordinates relative to the full source image.
    println!("{:?}", person.bounds);
}
// result.objects.truncated explicitly reports bounded output/candidate loss.
```

`Detector` is a synchronous, exclusively owned `Send` resource. It retains no
borrowed image. Errors are capability-owned `DeviceError`; failure does not
produce an empty successful result. Input supports single-scan baseline 8-bit
JPEG (up to 153,600 bytes), packed little-endian RGB565, and packed full-range
BT.601 YUYV with even width. All formats are limited to 640×480. JPEG decoding
skips non-pixel metadata; raw input converts only the rows needed for resizing.
Both paths use the same pixel-center interpolation and two reusable RGB rows
(3,840 bytes at the maximum supported width). MCU and upsampling workspace
remain decoder-owned. Providers report their model dimensions and localization
support. Requesting localization from a presence-only provider is unsupported.
This input-safety limit is separate from a platform's qualified real-time profile.

`service/person-detection` supplies one owned image, a lower-priority worker, a sampling
budget and temporal alert policy. Model execution cannot queue camera frames or
block the capture loop. The image format and source-frame identity travel with
the existing bounded buffer. The service joins the worker before releasing the HAL.
The camera application publishes presence, events and bounded boxes through the
application-level detection protocol. The gateway and iOS client own transport
and frame-matched presentation above the HAL; see
[delivery and ownership](../../docs/camera-detection-delivery.md). Remote
notifications remain separate work.

## Models and platform implementations

- `person-model`: unchanged Apache-2.0 MLPerf Tiny VWW, 96×96 RGB int8, Rust
  MicroFlow execution. No native inference SDK is needed. Weights and provenance
  are in [models/NOTICE](models/NOTICE); runtime patches are under
  `upstream/microflow`. This retains the previous baseline implementation.
- `pico-model`: unchanged MIT-licensed ESP-DL PICO_S8_V1, 224×224 RGB int8, with
  three person score/box heads. The shared Rust implementation validates and
  prepares source pixels, resizes, quantizes, decodes geometric confidence and DFL boxes,
  and applies bounded NMS. The host uses scalar SDK operators; ESP32-S3 uses its
  optimized SIMD operators. See [model notice](models/PICO-NOTICE).

These are internal dependency features, not user-facing product switches or
per-platform provider features. The camera-stream product profile selects PICO
and its sampling interval. The detector owns the 68 KiB MCU release PICO and
512 KiB VWW worker stack requirements. PICO keeps its previous 128 KiB
reservation for debug and 64-bit builds. The MCU reservation accounts for the
53,040-byte peak observed in the earlier WROOM production workload (about
23.6% headroom at the new reservation). CoreS3 replay measured 36,112 of
69,408 usable bytes (48.0% free). The firmware frontend includes the selected
model dependencies automatically. Use `--platform esp32s3-camera-stream-vww` for VWW or
`--platform esp32s3-camera-stream-video` for the video-only baseline. Products
without a detector dependency include neither model. Explicit features remain
available for standalone HAL qualification on the desktop OS profiles.
Configured products reject missing or conflicting model features. The
`pico-model` Cargo feature gates the complete PICO module, including its private
numerical adapter. Code inside that module has no model-selection cfgs, and the
build script compiles the SDK directly from that feature without a generated
alias or a profile predicate. Enabling the feature therefore requires the
prepared SDK even for an unbound build. Product profiles admit acquisition;
without a binding, normal and qualification acquisition return `Unsupported`. With PICO compiled, `open` supplies PICO; with
only VWW compiled, it supplies VWW. No model is implicitly a mock. Contract-only
builds work without either runtime. Upper layers inspect capabilities, not OS
or model identity, when requesting localization.

Private native glue lives beside its consuming implementation in
`src/compute/esp_dl/ffi/`; NuttX reuses the Rust model and owns its saved-SIMD-context
binding in `src/platform/nuttx/ffi/`. The native SDK launches no tasks, retains no
caller buffers and has no camera/network callbacks. NuttX prepares the calling
worker's `cop_ai` context only during numerical execution; context switches
preserve that state. A Rust lease serializes kernels and restores the prior
enabled state before releasing ownership, including unwind. JPEG/box processing
and idle time do not retain a newly enabled SIMD context. This adapter requires
the selected flat NuttX profile. An explicit `compute-core` resource pins numerical
execution and restores affinity after restoring SIMD state. Signed and unsigned
WROOM streaming profiles use the same CPU placement and reuse the existing
capture and detection workers.
Shared Rust behavior contains no platform/provider flags.

## Numerical SDK scope and ownership

`upstream/esp-dl/source.json` pins source revision, model bytes and every retained
source before and after the narrow SDK port. Preparation removes SDK dual-core
task launching and unused iostream initialization, and corrects a host pointer
alignment check. Module precision is fixed to S8 so unused S16/float dispatch
and kernels can be discarded. Generation rejects other precisions, and the
private SDK constructor rejects non-S8 modules. Weights and S8 kernels remain
unchanged. An attempted SDK dual-core path aborts; all generated calls
explicitly request single-core execution on the Rust-owned worker.

A fixed graph is generated from the pinned FlatBuffer at build time. The target
contains numerical operators and weights, with a 401,408-byte aligned activation
arena. Build-time largest-first placement saves 150,528 bytes over execution-order
placement and reaches this graph's peak-live-tensor lower bound. An output's
lifetime includes its producing operation, before inputs retire; the plan
keeps every result head alive through result copy. SDK tensor views borrow this
arena. The generated SDK owner explicitly deletes registered tensor views:
`ModelContext` otherwise skips them when it does not own a root allocation.
Operators and views are destroyed before the arena. LUT views have unique
owners; native bias packing owns its separate allocations. The opaque SDK graph
has one Rust owner and all calls require exclusive access.

The fixed numerical parameters are copied, unchanged, into one 16-byte-aligned
RAM block (343,120 bytes on S3), matching ESP-DL's preference for RAM-resident
weights. Tensor and LUT views retire before that block and the activation arena.
Failure to allocate the parameter block releases the activation arena before
returning an acquisition error. Model loading and flash access are not added.
The camera-stream product profile supplies 80 MHz PSRAM and a 64 KiB data cache
with 64-byte lines; its flash clock remains 40 MHz. These settings live in
platform wiring and do not enter shared image processing or detector policy.

No generic model loader, prebuilt FlatBuffer parser, encrypted model support,
flash/partition access, FreeRTOS emulation or SDK image/alert pipeline is linked.
The SDK subset is fetched explicitly; builds do not silently download models.
Keep MIT notices with distributions. The native C++ runtime has its own runtime
license/exception requirements.

## Build and qualification

```sh
python3 upstream/esp-dl/prepare.py
python3 tests/detection/check_product_composition.py
NXRS_PLATFORM=linux cargo test --locked -p nxrs-detector --features pico-model,person-model
NXRS_PLATFORM=linux cargo clippy --locked -p nxrs-detector -p nxrs-person-detection-service \
  -p nxrs-home-cam --all-targets \
  --features nxrs-detector/pico-model,nxrs-detector/person-model -- -D warnings
python3 tools/check-architecture.py
python3 -m unittest discover -s tests/host -p test_architecture.py
```

`NXRS_PICO_SDK` can point at an explicitly prepared source directory. The build
verifies its full inventory against the reviewed hashes. Host PICO builds need a
C++17 compiler/runtime. The ESP32-S3 factory build supplies the actual NuttX
headers and pinned Xtensa C++ compiler. Other CPU/SDK combinations require their
own numerical and physical qualification.

```sh
NXRS_PLATFORM=linux cargo run --release --locked -p nxrs-detector --features person-model \
  --example evaluate-vww -- /path/to/prepared/manifest.tsv
NXRS_PLATFORM=linux cargo run --release --locked -p nxrs-detector --features pico-model \
  --example evaluate-pico -- /path/to/prepared/manifest.tsv /private/tmp/pico-boxes.tsv
bash tests/nuttx-std/stream/build.sh
# Serial-only corpus fixture, without a listener or Wi-Fi/camera startup:
bash tests/nuttx-std/stream/build.sh --probe
```

Run `python3 tests/detection/check_pico_asan.py` for the SDK ownership sanitizer
and allocation-balance check, including on macOS without LeakSanitizer.
The [PICO performance follow-up](../../docs/camera-performance.md#pico-performance)
records stage timings and current concurrent throughput. The
[original PICO qualification report](../../docs/camera-pico-qualification.md)
keeps paired accuracy, localization and earlier physical measurements.

PICO preprocessing writes quantized RGB directly into the exclusively owned
SDK input tensor. This removes a 150,528-byte redundant allocation and copy.
The row interpolation retains the same Q8 pixel-center weights and final Q16
rounding. The native execution lease still covers synchronous numerical work.

The evaluator records full HAL-call latency; it does not expose or separately
claim preprocessing time. Dataset preparation remains in `tests/detection`.
Video FPS, per-inference time, inference cadence and detection accuracy are
separate measurements. Static-image accuracy cannot establish false alerts per
hour or night/IR reliability. PICO's higher recall at the existing threshold
comes with increased false positives; retain field qualification and expiry.

The fixed PICO graph contains 84 convolution operations. The ESP-DL port uses
a fixed two-entry argument array for its one- or two-task convolution
partition, eliminating one vector allocation per convolution invocation.
Both split tasks retain the original shared scratch ownership. On CoreS3,
the convolution dispatch loops execute from IRAM alongside the existing
SIMD implementation. In the ordered streaming control the median inference
pipeline time was 586 ms versus 616 ms, and median detector CPU time was
352 ms versus 356 ms. The signed product uses about 8 KiB more instruction
SRAM. The camera guide records simultaneous video throughput and target
memory observations. [CoreS3 live latency](../camera/README.md#cores3-live-latency).

For per-stage qualification, build with `pico-model,probe` and use
`detector::qualification::open` and `Profiled::timings()`. This opt-in witness
observes the same Rust pipeline and selected kernel. Ordinary `open` supplies
an empty observation closure; it stores no timings and reads no clock. The
`--probe` stream fixture reports JPEG decode, accumulated row resize/quantization,
numerical-call and postprocessing wall time. Its numerical interval includes
the scoped compute lease and tensor copies. Production builds use the default camera-stream profile, with no probe feature
or batch endpoint.
