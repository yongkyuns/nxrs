# Camera performance and detector evaluation

Achieving smooth video while detecting people requires separate budgets for
capture, JPEG processing, inference and networking. The tests here answer four
engineering questions with distinct configurations. Measure the shipped camera
profile and its actual client before using any one result as an application budget.

| Question | Recorded finding and scope |
| --- | --- |
| Where is inference time spent? | [PICO pipeline](#pico-detection-and-video): 618.6 ms fell to 266.5 ms in the isolated ten-image single-core ESP32-S3 probe; numerical work and image preparation both matter. |
| Can inference run alongside video? | [Dual-core execution](#dual-core-detector-execution): the ten-minute 500 ms sampling fixture achieved 1.96 detections/s and recovered to about 17.8 receiver-decoded FPS after an induced Wi-Fi reconnect. |
| What needs flash and RAM? | [Camera and TLS footprint](#camera-and-tls-footprint): the 1,027,064-byte Wi-Fi/TLS image is a separate interoperability fixture without a detector model. |
| Which detector fits a camera? | [Pretrained detector comparison](#pretrained-detector-comparison): fixed-image calibration and the CamS3 replay showed that quantized NanoDet has a different recall/false-positive trade-off, but its native graph was too slow for the existing cadence. |

Video FPS measures frames decoded by the test receiver; detection rate counts completed calls. Accuracy tests use named frozen datasets. None of these metrics alone determines user-visible video smoothness or alarms per camera-hour. See [camera detection delivery](camera-detection-delivery.md) for the runtime contracts and each study for its exact build, limits and reproduction evidence.

<span id="pico-performance-pico-detection-and-video-performance-on-esp32-s3"></span>
<span id="pico-performance"></span>

## PICO detection and video

This study measured the cost of JPEG-to-person detection and its effect on concurrent camera streaming. It evaluated image preparation and memory configuration while keeping the PICO model and detection policy unchanged. The results describe the October 22, 2026 single-core firmware; later [SMP measurements](camera-performance.md#camera-smp) use a different execution configuration.

<span id="pico-performance-test-setup"></span>

### Test setup

| Item | Tested configuration |
| --- | --- |
| Device | Freenove ESP32-S3 N16R8 with OV3660 camera; flat NuttX; one 240 MHz core |
| Model | PICO_S8_V1, 224×224 RGB int8; ESP-DL v3.3.0 at `998b76af271101b1a09b005958ed9e97ec8925a0`; unchanged weights |
| Controlled input | Ten frozen 320×240, quality-81 JPEGs from the COCO/VWW holdout: five evenly spaced samples per class |
| Original configuration | 40 MHz PSRAM; 32 KiB data cache, 32-byte lines; model parameters read from flash |
| Selected configuration | 80 MHz PSRAM; 64 KiB data cache, 64-byte lines; RAM-resident parameters; shared Rust resize optimization; 40 MHz flash retained |
| Streaming configuration | Selected memory settings; 750 ms requested detection interval; 128 KiB requested detector-worker stack |
| Firmware identity | Production image SHA-256 starts `5f9a59be4099`; full hash, configuration and source hashes in the [build record](../tests/detection/results/2026-10-22-pico/production-provenance.json) |

<span id="pico-performance-procedure-and-measurement-boundaries"></span>

#### Procedure and measurement boundaries

| Test | Procedure | Measurement |
| --- | --- | --- |
| Isolated stage comparison | Same ten JPEGs for each configuration; camera and Wi-Fi stopped | Mean wall time per stage; native millisecond resolution; file I/O and USB transfer excluded |
| Output equivalence | Same 800 COCO/VWW and 200 Open Images JPEGs before/after optimization | Native scores, box counts and truncation flags; separate host score and box-coordinate comparison |
| Streaming endurance | Detection disabled for 60 s, then enabled for 600 s in the non-profiling image | Receiver-decoded FPS, completed detections, failures, discards and sampled memory |
| Recovery | 120 s with a ten-second stalled reader, client reconnection every 30 s and Wi-Fi reconnection at 40 s | Receiver progress, gaps and detector progress during deliberate interruptions |
| Concurrent CPU observation | Separate profiling images at 500 and 750 ms intervals; a worker-CPU probe at 750 ms | CPU busy, detector CPU time, call wall time and completed detections |

The stage intervals cover JPEG validation/decoding, Q8 bilinear resize plus quantization, numerical execution including its compute lease and copies, and confidence/box decoding plus bounded NMS. Wall time includes preemption. The production streaming image excludes the serial batch and stage-profiling endpoints.

<span id="pico-performance-assumptions-and-limits"></span>

#### Assumptions and limits

The ten-image probe measures execution cost, not detection accuracy. It is one controlled sample set, not a confidence interval. Streaming uses a live scene and different durations, so the disabled/enabled figures are observations rather than a precisely paired estimate of overhead.

**Video FPS means frames decoded by the test receiver.** It does not measure iPhone rendering, and an average FPS cannot exclude brief stalls. Detection cadence counts completed calls; it is neither the requested sampling interval's reciprocal nor the isolated model's maximum throughput. These runs did not qualify SSH, later two-core firmware, night/IR accuracy or multi-day operation.

<a id="pico-performance-reference-and-timing-boundaries"></a>
<a id="pico-performance-controlled-stage-measurements"></a>

<span id="pico-performance-isolated-detection-results"></span>

### Isolated detection results

| Mean stage time | Original | Selected |
| --- | ---: | ---: |
| JPEG decode | 118.7 ms | 83.7 ms |
| Resize and quantization | 140.7 ms | 47.4 ms |
| Numerical execution | 355.4 ms | 131.6 ms |
| Postprocessing | 3.7 ms | 3.7 ms |
| **Complete call** | **618.6 ms** | **266.5 ms** |

The selected configuration reduced complete-call time by about 57%, or a 2.3× speedup. The resize change retained the same Q8 rounding while reusing coordinates and row bounds. RAM-resident parameters, faster PSRAM and the larger cache reduced the numerical and image-processing intervals. The [original control matrix](history/camera-pico-study.md#controlled-stage-measurements) separates the incremental changes; the two endpoints above represent their combined effect.

Across the full 1,000-image rerun, native scores, box counts and truncation flags matched the earlier results exactly. Native box coordinates were not recorded. The separate host rerun produced identical scores and byte-identical box tables. This supports output preservation within those observations, rather than a new accuracy claim.

<a id="pico-performance-ownership-portability-and-resource-costs"></a>

<span id="pico-performance-resource-cost"></span>

#### Resource cost

The selected implementation holds a 343,120-byte aligned parameter block in addition to the existing 551,936-byte activation arena. Increasing cache capacity consumes another 32 KiB of internal SRAM. The Rust provider owns these lifetimes and the scoped native compute state; the shared detector API and alert policy do not inspect the platform or memory configuration.

<a id="pico-performance-final-production-firmware-on-the-physical-camera"></a>

<span id="pico-performance-concurrent-video-and-detection-results"></span>

### Concurrent video and detection results

| Production run | Receiver-decoded video | Completed detections | Inference failures | Camera discards |
| --- | ---: | ---: | ---: | ---: |
| Detection disabled, 60 s | 17.79 FPS | — | — | 0 |
| Detection enabled, 600 s | 17.77 FPS | 797 | 0 | 0 |
| Deliberate interruptions, 120 s | 16.72 FPS | 159 | 0 | 0 |

The 600-second run achieved **1.328 detections/s**. Mean call wall time was 510.432 ms and the maximum was 713 ms. This exceeds the isolated call's 266.5 ms mean because streaming and detection share the core. The recovery run's largest receiver gap was 5.203 seconds; its lower aggregate FPS includes the deliberate disruptions.

Sampled user heap was 2,493,664–2,530,136 bytes and kernel heap 58,544–63,920 bytes. Observed detector stack use was 53,040 of 130,840 usable bytes. Both enabled runs returned to 22,368 user-heap bytes and 53,208 kernel-heap bytes in repeated post-shutdown samples. These are observed lifecycle and high-water results, not general leak-freedom or worst-case stack guarantees.

<a id="pico-performance-complete-corpus-and-concurrent-cpu-measurements"></a>

<span id="pico-performance-cpu-headroom"></span>

#### CPU headroom

| Separate profiling run | Receiver-decoded video | Detections in 60 s | Median CPU busy |
| --- | ---: | ---: | ---: |
| Requested 500 ms interval | 17.78 FPS | 99 | 99.7% |
| Requested 750 ms interval | 17.78 FPS | 79 | 88.15% |

The 500 ms setting left almost no observed CPU headroom on this single-core configuration. A further 750 ms probe measured 283.563 ms mean detector-thread CPU time versus 588.853 ms wall time across 75 calls after startup. NuttX's thread accounting can include interrupt work attributed to that worker. These figures explain why call wall time under streaming load is not the model's CPU cost.

<span id="pico-performance-interpretation"></span>

### Interpretation

**The original slowdown had both memory and preprocessing causes.** With the model unchanged, copying parameters to RAM reduced numerical time from 355.4 to 277.2 ms. Later in the controlled sequence, raising PSRAM speed reduced it from 277.2 to 177.9 ms, and the larger cache reduced it to 131.6 ms. These interventions support memory-access sensitivity as a major cause; they do not measure cache-miss counts or pure bandwidth saturation. Separately, reusing resize coordinates and row bounds reduced resize/quantization from 142.0 to 52.5 ms in its adjacent control. Compiler optimization of the decoder alone barely changed total time. [Controlled sequence](history/camera-pico-study.md#controlled-stage-measurements).

**The optimized pipeline has two comparable costs.** Numerical execution is about 49% of the selected 266.5 ms call; JPEG decoding is 31%, resizing 18% and postprocessing 1%. Even halving numerical time would reduce the total only to about 200.7 ms, a calculated 1.33× speedup if everything else stayed fixed. Eliminating postprocessing would save only 3.7 ms. Reducing decode/resize work is therefore as relevant as tuning the model, provided it preserves input mapping and detection quality.

**Live cadence is constrained by shared execution capacity.** In the worker probe, roughly 284 ms of charged CPU work occupied 589 ms of wall time. That difference is consistent with the worker waiting while other work runs; it is not all extra inference computation. The 500 ms profile's 99.7% busy observation leaves little headroom for bursts or maintenance. The later [SMP study](camera-performance.md#camera-smp-500-ms-sampling) demonstrates a separate, already-tested route to higher cadence; its differing inputs and timing scope prevent treating it as another row in this isolated comparison.

<a id="pico-performance-conclusions"></a>

<span id="pico-performance-conclusions-and-next-qualification"></span>

### Conclusions and next qualification

The selected implementation made detection cheaper without changing the measured outputs. For users, the useful outcome is **fresh detections alongside timely video**, rather than maximum standalone inference rate. Average decoded FPS alone is insufficient: the tests did not measure phone render gaps, and recovery intentionally included a multi-second interruption.

An existing [short SSH coexistence test](dropbear-ssh.md#two-core-wroom-maintenance-image) covers shell activity and gateway-decoded video. The highest-value extension is a paired run on the current maintenance image with the same scene or replay: detection disabled/enabled, actual phone rendering, and an active SSH session. Record frame-gap p95/p99/max, detection age/completion cadence, CPU headroom and recovery across renewal/reconnect. This tests the user-visible failure mode beyond that short gateway observation.

If profiling still shows preparation near half the call cost, evaluate one change that reduces redundant decoding, resizing or copying. Compare the same input/output corpus and stage CPU times, then accept it only if live frame gaps and detection freshness improve without reducing recall or breaking SSH and recovery. The observed split gives no reason to prioritize small postprocessing savings.

<a id="pico-performance-reproduction"></a>

<span id="pico-performance-evidence-and-reproduction"></span>

### Evidence and reproduction

- [Numeric evidence](../tests/detection/results/2026-10-22-pico/) and [production provenance](../tests/detection/results/2026-10-22-pico/production-provenance.json): stage tables, equivalence, CPU observations, endurance and recovery records.
- [Original study and commands](history/camera-pico-study.md): full configuration matrix, pinned vendor comparison, ownership tests and rejected controls. The reproduction commands describe that study's revision.
- [Detector accuracy](camera-pico-qualification.md), [alternative-model screening](camera-performance.md#camera-detector-alternatives) and [detection delivery](camera-detection-delivery.md) cover separate questions.


<span id="camera-smp-detector-smp-qualification"></span>
<span id="camera-smp"></span>

## Dual-core detector execution


Numerical inference can compete with capture for CPU time. On these dual-core ESP32-S3 builds, the profile places the synchronous PICO computation on core 1. Capture and detection keep their existing Rust workers. The scope is signed WROOM builds and the unsigned `esp32s3-camera-stream` profile, both with two NuttX CPUs and a 500 ms observation interval. NuttX schedules the rest of the pipeline normally.

The NuttX factory validates placement before enabling SIMD. Rust serializes
numerical execution and restores SIMD state before restoring affinity, including
unwind. Placement/restoration failures retire the kernel. The SDK remains
synchronous and single-threaded. App and service code has no CPU/OS knowledge.

Qualification found a pinned NuttX scheduler bug: changing affinity with an
empty ready queue updated the mask without migrating the running task. Patch
0105 corrects that condition; the host test executes the actual pinned function
and reproduces the original failure. Rust still verifies the actual CPU.

Build the existing stream fixture with `--profile esp32s3-camera-stream
--probe`; use `--profile esp32s3-camera-stream-single-core --probe` for the
single-core control.
SMP accounting uses the common 1 ms scheduler clock. Independent CCOUNT and
overflow correction are disabled. Fixture CPU observations use `perf_convert`
with the caller's current active slice, including attributed interrupts; CPU
busy averages both cores. Wall
latency, CPU time, observation cadence and decoded video FPS are separate metrics.

On the Freenove ESP32-S3 N16R8/OV3660, eight calls alternating the two committed
96×96 witnesses preserve all numerical output fingerprints, scores and box
counts. This is a regression/performance probe, not an accuracy corpus.
The earlier 60-second comparison of source `48f187d0` used a 750 ms interval
at 320×240, quality 81. Use `--sample-ms 750` in the fixture to reproduce
that interval.

| Measurement | Single core | SMP, one numerical worker |
| --- | ---: | ---: |
| Mean JPEG-to-detections wall time, startup included | 589.0 ms | 460.4 ms |
| Mean wall time, last 40 recorded calls | 584.2 ms | 493.0 ms |
| Mean caller CPU time, startup included | 287.2 ms | 396.1 ms |
| Decoded video FPS | 17.79 | 17.79 |
| Completed detections | 79 | 79 |
| Detection failures | 0 | 0 |
| Driver frame discards | 0 | 0 |

The probe image grows from 1,704,372 to 1,705,020 bytes. SMP adds 2,304 bytes of
linked IRAM, 8,528 bytes of linked DRAM and 3,332 bytes of median kernel heap.
User heap stays about 2.26 MiB; both runs use 53,632 bytes of the 128 KiB detector
stack. These are probe/profile costs, not signed production image measurements.

Two extra-helper/Conv-partition placements regressed live latency to 587–590 ms;
that implementation was removed. Whole-run means include unequal viewer startup
periods: SMP initially captured without delivering to a viewer for longer. The
last 40 recorded calls occur after both viewers are active; their lower SMP
mean is descriptive evidence from one short run with unmatched live inputs,
not a controlled speedup. Earlier controls showed video variability and some
discards.

<span id="camera-smp-500-ms-sampling"></span>

### 500 ms sampling

Two 60-second runs per setting on the same SMP image averaged 1.91 detections/s
at 500 ms and 1.30 at 750 ms, with about 17.8 decoded FPS in both cases.
A ten-minute run at 500 ms completed 1,176 detections (1.96/s) with 514 ms p95
inference latency, zero inference failures and zero camera-driver drops.
After a forced Wi-Fi reconnect at five minutes, decoded video returned to
about 17.8 FPS and median heap use stayed level. The longest gap between decoded
frames was 5.21 seconds. The 500 ms runs used the fixture's interval override.
Thermal and power behavior remain unqualified.

<span id="camera-smp-signed-firmware"></span>

### Signed firmware

On ESP32-S3 with SMP and PSRAM enabled, NuttX atomic APIs, compiler atomic
libcalls and the Rust bounded-channel gate use an internal-RAM spinlock. The
kernel includes the upstream heap-lock fix for interrupted mutex waits. RF
entropy requires active Wi-Fi. Signed updates wait for station shutdown before
writing flash. Each flash operation waits for both CPUs to restore cache and
interrupts.


<span id="esp32s3-tls-resources-esp32-s3-cameratls-resource-qualification"></span>
<span id="esp32s3-tls-resources"></span>

## Camera and TLS footprint

A connected camera needs room for its application and runtime as well as the TLS handshake and records. This study accounts for both flash and live memory in one ESP32-S3 camera/Wi-Fi/TLS interoperability fixture. Use it to see which components consume the budget. A shipping camera needs its own matched measurement.

The fixture used size optimization, link-time optimization (LTO), and immediate abort. Its complete NuttX image is **1,027,064 B (1.027 MB / 0.979 MiB)**. Measured source `c507da6d98fbb3016677949f7b737a5ae80ac462` has the same tree as merged main `409445b24850a9d347245ecd305aa3210d2f90ad`. Image SHA-256: `d82fe42f9c6892d1e50b2087f67cb571c36844b3dd8a12ce6962f2abcd87f469`. The build recipe is in [Device TLS](../shared/tls/README.md).

<span id="esp32s3-tls-resources-flash-breakdown"></span>

### Flash breakdown

| Retained component | Bytes |
| --- | ---: |
| Vendor radio archives: 802.11, packet processing, PHY, ESP-NOW | 250,154 |
| Radio SDK crypto, inside `libarch.a` | 94,470 |
| Remaining architecture/native SDK, including radio glue | 133,790 |
| Application Mbed TLS/PSA native objects and ABI bridge | 108,018 |
| Rust fixture, services, TLS adapter and application constants | 79,649 |
| Named Rust std/core/alloc sections | 36,036 |
| NuttX scheduler, heap, binary loading and core | 35,296 |
| NuttX networking | 36,162 |
| NuttX VFS/filesystems | 26,990 |
| NuttX generic drivers | 23,817 |
| C/math/compiler runtime | 36,775 |
| NSH and network utilities | 37,683 |
| Startup/board/Xtensa support | 7,511 |
| Merged strings, shared ownership | 48,620 |
| Linker fill/unowned ranges within loadable sections | 7,830 |
| **Loadable sections** | **962,801** |
| Image alignment gaps | 64,203 |
| Image headers/checksum padding | 60 |
| **Flash binary** | **1,027,064** |

These are retained bytes, not additive savings from disabling components.
String merging, Rust inlining and LTO prevent exact per-source ownership;
shared strings are counted once and remain separate. The Rust fixture/services
row includes 36,936 B of named endpoint sections, 10,016 B of stream-service
sections and 9,483 B of TLS-adapter sections. Inlined work can belong to its
caller. No detector model is selected by this profile.

The radio SDK's prefixed crypto and the application's shared Mbed TLS/PSA
are both retained: together, 202,488 B of attributed native code/data. Different
versions/configurations and callers prevent simply removing one. Rust std's
named sections are a smaller part of this image. The fixture retains multiple
protocol cases, synthetic images, file-based test PKI, output and a shell.

The SDK and ABI bridge now compile into separate function/data sections so the
existing linker can discard unused routines. A matched endpoint build with the
same pinned tools, platform, TLS policy and application gives:

| Measurement | Combined sections | Function/data sections | Reduction |
| --- | ---: | ---: | ---: |
| Loadable code/data | 962,801 B | 934,521 B | 28,280 B |
| Flash binary | 1,027,064 B | 1,023,556 B | 3,508 B |
| Static BSS | 83,224 B | 83,216 B | 8 B |

The clean control is `4223a5fffeb9c0d798205c9add660f56a27c1c5a`; the sectioned
build is `f3802e60b2e6c209d3ef28100f4a92ee7714a182`. Alignment absorbs most
of the payload saving. Native SDK/sanitizer/CSR controls and TLS1.2/1.3 peers
pass on the host; this does not qualify physical timing or runtime memory.
The size tool follows SDK input ownership through the partial link, rather
than guessing ownership from C section names.

Next measure the actual camera entry point separately from this multi-case
fixture. Radio configuration and shell trimming need independent comparisons.
Compare loadable sections alongside `.bin` length when evaluating changes.

Reproduce the breakdown without rebuilding or accessing hardware:

```sh
python3 tools/esp32s3-image-size.py target/esp32s3-camera-tls > image-components.json
```

Configured dependencies identify radio-crypto objects; the GNU map supplies
final ranges after relaxation. Discarded/debug sections and dummy address
windows are excluded. JSON records input hashes, section totals and components.

<span id="esp32s3-tls-resources-ram-and-physical-checks"></span>

### RAM and physical checks

The baseline reserves **177,016 B of static RAM/address space**: 67,584 B IRAM,
109,372 B DRAM and 60 B RTC storage. This includes initialized data, BSS,
startup stack and linker reservations; aliased DRAM dummy space is counted once.
It excludes dynamic task stacks, camera/DMA buffers, Wi-Fi buffers, TLS heap and
fragmentation. It is **not a runtime peak**. ELF debug data is not flashed.
For example, the profile configures a 614,400 B camera DMA buffer budget;
that is a separate runtime resource, not part of the 1 MB flash figure.

The fixture-only `entropy-probe` executable observes nonblocking `/dev/random`
reads without printing samples or enabling TLS. In the existing build recipe,
use `--manifest-path tests/nuttx-std/wifi/Cargo.toml --app-package nxrs-std-wifi
--bin entropy-probe --command entropy_probe --stack-size 8192` and add both
`--target-c-source tests/nuttx-std/wifi/ffi/entropy-flags.c` and
`--target-c-source tests/nuttx-std/wifi/ffi/credentials.c`.

After preserving the original image, an exclusively owned board can run
`entropy_probe cold` before RF starts, `entropy_probe active` after `ifup wlan0`,
and `entropy_probe stopped` after `ifdown wlan0`. Interface-up alone does not
establish active RF: the profile permits disconnected-station power saving.
`entropy_probe station` reuses the Wi-Fi fixture's raw, no-echo credential input,
association/DHCP, disconnect and joined shutdown; it samples while connected and
again after shutdown. Credentials never enter shell arguments or history.
Confirm actual RF state and
zero NSH exit status each time. It checks 224 reads across seven boundary sizes,
the 32-byte cap, untouched suffixes and unavailable-source refusal. The active
case requires successful output; it reports contention and maximum observed
duration. This cannot preempt a stalled call, establish entropy quality or prove
worst-case latency. Clock resolution also limits timing.

For pre-radio startup observations, add
`--overlay tests/nuttx-std/wifi/cold-start.overlay.toml` to the fixture build, then run
`entropy_probe cold` before `ifup wlan0` and `entropy_probe station`.
NXInit also starts networking
when `NETUTILS_NETINIT` is enabled, independently of NSH. The overlay disables
both startup paths and releases their inherited address settings. The builder
verifies the resulting configuration and mandatory requirements. A reset/startup
observation does not qualify a power-loss cycle or the bootloader's earlier
entropy source.

On a physical ESP32-S3, three station connection/shutdown cycles produced:

| State | Successful reads | Bytes | Unavailable reads |
| --- | ---: | ---: | ---: |
| Associated, DHCP complete | 672 | 12,960 | 0 |
| Disconnected, provider joined | 0 | 0 | 672 |

Each cycle passed the 32-byte cap, untouched-suffix and zero-NSH-status checks.
The maximum observed read was 1 ms with a 1 ms scheduler tick; this is neither
an entropy-quality assessment nor a worst-case latency bound. The clean measured
source is `2db83dd03fbd7730fa23e60552b5722e02e7907f`; image SHA-256 is
`230538a4b5036d6e65118f91df7edc9c4dfaa337230f95c83a6604492d4c4d53`.
Interface-up without association had refused every read, so it is insufficient
as the active test prerequisite. This observation does not identify which driver
guard caused refusal or independently qualify disconnected power saving.
The original 16 MiB flash was restored and separately verified. Its camera
supervisor resumed, and three advancing 320×240 source JPEGs decoded on the Mac;
this recovery check does not qualify gateway or phone playback.

The guarded RF source admits TLS with active Wi-Fi and with PM and auto-sleep
disabled. On SMP the SDK sampler serializes calls and times each output word
on its owning core. A controlled single-core run passed mutual TLS, rejection of
unenrolled peers/plaintext, fresh-time loss, Rust gateway ingest, decoded WHEP
playback and finalized H.264 recording. The original firmware was restored and
independently verified afterward. [PR #197](https://github.com/yongkyuns/nxrs/pull/197)
contains the validation and build provenance.

The camera/TLS image remains 1,020,408 B. Preparing immutable enrollment once
and enabling the upstream P-256 prime reduction avoids repeated slow validation:
observed startup validation was about 0.98 s and client TLS 1.3 negotiation 0.37 s.
The observed TLS stack high-water was under 16 KiB with a 64 KiB allocation;
whole-application heap snapshots were about 1.08 MB user and 59 kB kernel.
These observations do not bound every workload or establish heap peaks.

This development path uses volatile keys and trusted USB enrollment/time for
each boot. Persistent provisioning, autonomous trusted time, physical source
health, power-loss cycles and worst-case execution/reseed measurements remain
separate product gates. Phone playback is not qualified by the Mac receiver.


<span id="camera-detector-alternatives-pretrained-person-detector-comparison"></span>
<span id="camera-detector-alternatives"></span>

## Pretrained detector comparison

This study evaluated whether available FOMO or NanoDet weights offered a better person-detection tradeoff than the camera's PICO model. It compared frozen images at a fixed threshold, without retraining or changing the production detector. The October 22, 2026 results apply to the named checkpoints, not to every model in those families.

<span id="camera-detector-alternatives-test-setup"></span>

### Test setup

<span id="camera-detector-alternatives-models-and-execution"></span>

#### Models and execution

| Model | Input and weights | Execution used for this comparison |
| --- | --- | --- |
| PICO reference | PICO_S8_V1, 224×224 RGB int8 | Previously qualified frozen host/device results |
| Norik FOMO | 64×64 RGB; public snapshot `159781`; int8 and float32 exports | Exported Edge Impulse WASM SDK |
| Jahou FOMO | 96×96 RGB; public snapshot `278974`; int8 and float32 exports | Exported Edge Impulse WASM SDK |
| NanoDet-m-0.5x | 320×320 float32; pinned checkpoint and v0.4.2 source | Upstream PyTorch CPU model and decoder, one thread |

All alternatives ran on an arm64 macOS host; the retained environment record does not identify the CPU model. Five configurations each processed all 1,000 images. Independent TensorFlow Lite runs also evaluated both int8 FOMO exports on the same corpus, adding 2,000 image evaluations. Exact model, source and export hashes are in the [artifact manifest](../tests/detection/alternatives.json).

<span id="camera-detector-alternatives-datasets-and-scoring"></span>

#### Datasets and scoring

| Evaluation | Sample and label definition | Measurement |
| --- | --- | --- |
| COCO/VWW presence | 800 JPEGs: 400 positive, 400 negative; positive means an annotated person's area exceeds 0.5% of the image | Image-level accuracy, person recall and false-positive count |
| Open Images presence | 200 JPEGs: 100 positive, 100 negative; explicit human labels for any person | Same presence metrics, reported separately because the label rule differs |
| COCO boxes | 764 non-crowd images containing 1,282 people | Person precision, recall and F1 at IoU 0.5, score 0.5 and at most ten boxes/frame |
| Host execution | COCO/VWW runs after two warm-up calls per configuration | Mean JPEG preparation + inference + postprocessing time; file reads and IPC excluded |

Every model used score threshold **0.5**, without threshold tuning on these samples. Model scores are not calibrated to the same probability. FOMO presence counted accepted centroids within image content; NanoDet presence counted accepted person boxes. FOMO centroids were not scored as full person bounds. The box figures are fixed-threshold metrics, not COCO mAP.

FOMO used each project's `fit-long` preprocessing: centered black letterboxing, Lanczos resizing and RGB888 values passed to its SDK DSP. NanoDet used its upstream aspect-preserving validation transform and normalization. Input hashes and dataset manifests were checked before evaluation.

<span id="camera-detector-alternatives-assumptions-and-limits"></span>

#### Assumptions and limits

The balanced static samples do not estimate field prevalence, false alarms per hour, temporal incident recall or night/IR reliability. Complete independence from model training data was not established: recognizable Jahou COCO filenames did not overlap this sample, but other training names and base-model membership remain unknown.

The host timings include different runtimes and preparation paths. They do not isolate architecture efficiency and cannot predict ESP32-S3 throughput. No alternative was flashed, so the study provides no alternate-model device RAM, concurrent video or joined-shutdown result. Public SDK licensing and deployment terms are also separate from this accuracy screen.

<a id="camera-detector-alternatives-primary-results"></a>

<span id="camera-detector-alternatives-presence-results"></span>

### Presence results

<span id="camera-detector-alternatives-cocovww-400-positive-and-400-negative-images"></span>

#### COCO/VWW: 400 positive and 400 negative images

| Model | Accuracy | Person recall | False positives / 400 negatives |
| --- | ---: | ---: | ---: |
| PICO reference | 86.00% | 89.75% | 71 |
| Norik FOMO int8 | 53.125% | 89.25% | 332 |
| Jahou FOMO int8 | 59.00% | 74.00% | 224 |
| NanoDet-m-0.5x | 85.125% | 73.00% | 11 |

<span id="camera-detector-alternatives-open-images-100-positive-and-100-negative-images"></span>

#### Open Images: 100 positive and 100 negative images

| Model | Accuracy | Person recall | False positives / 100 negatives |
| --- | ---: | ---: | ---: |
| PICO reference | 76.50% | 67.00% | 14 |
| Norik FOMO int8 | 52.50% | 94.00% | 89 |
| Jahou FOMO int8 | 60.00% | 83.00% | 63 |
| NanoDet-m-0.5x | 71.50% | 43.00% | 0 |

Both FOMO checkpoints classified many negative images as containing people. Their float32 exports and the independent int8 TensorFlow Lite screen showed the same qualitative weakness. The latter used raw heatmap maxima, so it corroborates the screening result without establishing numerical equivalence with SDK centroid processing. [Full precision/runtime results](history/detector-screening-study.md#primary-results).

NanoDet produced fewer false positives than PICO in both datasets, at the cost of lower person recall. A single fixed threshold does not establish which model has the best achievable operating point after calibration.

<span id="camera-detector-alternatives-box-localization-results"></span>

### Box-localization results

| Model | Precision | Recall | F1 |
| --- | ---: | ---: | ---: |
| PICO reference | 83.18% | 41.65% | 55.51% |
| NanoDet-m-0.5x | 92.54% | 30.97% | 46.41% |

NanoDet produced 397 true positives, 32 false positives and 885 false negatives. Its accepted boxes were more precise, but it located fewer of the annotated people. Image-level presence recall and per-person box recall measure different outcomes.

<a id="camera-detector-alternatives-performance-and-qualification-limits"></a>

<span id="camera-detector-alternatives-host-execution-results"></span>

### Host execution results

| Alternative implementation | Mean measured pipeline time |
| --- | ---: |
| Norik int8 / WASM SDK | 0.741 ms |
| Jahou int8 / WASM SDK | 1.160 ms |
| NanoDet float32 / PyTorch | 8.974 ms |

FOMO's small host execution cost did not compensate for its false-positive rate in this screen. These host observations are not comparable to the [physical PICO streaming measurements](camera-performance.md#pico-performance).

<span id="camera-detector-alternatives-interpretation"></span>

### Interpretation

**False positives, rather than host speed, disqualify these FOMO checkpoints at the tested threshold.** Norik marked 83% of COCO/VWW negative images and 89% of Open Images negatives as positive; Jahou marked 56% and 63%. Similar outcomes from float32 exports and a second int8 engine make quantization alone or one runtime defect unlikely explanations. Training-domain mismatch and score calibration remain plausible causes, not demonstrated ones. The screen does not isolate input resolution or model architecture as the dominant cause.

**NanoDet makes a different error tradeoff.** On COCO/VWW it reduces false positives from PICO's 71 to 11, but also reduces person recall from 89.75% to 73%. Higher box precision alongside lower box recall means fewer incorrect boxes and more missed people. A user prioritizing fewer nuisance alerts may prefer that tradeoff; one prioritizing incident recall may not. Neither model's score 0.5 represents a matched operating point, so the table cannot establish the best achievable tradeoff.

**Presence and localization answer different product questions.** PICO's 89.75% COCO/VWW presence recall means it often finds some person in a positive image; its 41.65% box recall means many individual annotated people remain unlocalized. Multi-person coverage therefore needs per-person evaluation. The lower Open Images presence results cannot be attributed solely to domain shift: that dataset labels any person, while the VWW rule labels images containing only sufficiently small people as negative.

Balanced-image accuracy is also a poor proxy for an always-on alarm. When person-free scenes dominate, even a modest false-positive rate can generate many positive frames. Consecutive frames are correlated, so multiplying independent per-frame error probabilities would not predict the service's temporal-confirmation false-alarm rate.

<a id="camera-detector-alternatives-conclusions"></a>

<span id="camera-detector-alternatives-conclusions-and-next-qualification"></span>

### Conclusions and next qualification

### Comparison at a common false-positive budget

Calibrate the score threshold on a deterministic stratified half of the
800-image COCO/VWW sample, then evaluate the remaining 400 images and all
200 Open Images samples. Reuse the frozen per-image scores:

```sh
python3 tests/detection/compare_operating_points.py --budget 0.05
```

| Model | Threshold | COCO holdout false positives / recall | Open Images false positives / recall |
| --- | ---: | ---: | ---: |
| PICO | 0.708 | 5/200 / 67.5% | 5/100 / 44.0% |
| VWW | 0.673 | 8/200 / 59.0% | 4/100 / 40.0% |
| NanoDet-m-0.5x | 0.499 | 1/200 / 72.5% | 0/100 / 43.0% |

Both tested FOMO models rejected all positives at thresholds meeting this
budget. At a stricter 2.5% calibration budget, PICO selects 0.766.
On the same COCO holdout, raising PICO's threshold from 0.500 to 0.766
reduces false positives from 24/200 to 1/200 and recall from 89% to 63.5%.
On Open Images, false positives decrease from 14/100 to 4/100 and recall
from 67% to 37%. These are raw image-level score comparisons. Archived PICO boxes agree with those image-level
decisions at all three thresholds. Temporal confirmation is a further
requirement for an alert.

On a physical CamS3 aimed at a person-free scene, the original policy
reported Person throughout a 60-second decoded stream (736 frames). With
the service's minimum box score at 0.766, the same scene reported Clear
throughout (726 frames). Both measured 12.52 decoded FPS with no missing
source sequences. This is a matched scene check, not a field false-alarm
rate or a measure of person recall.

### Quantized NanoDet on CamS3

The full 320 × 320 NanoDet was quantized with signed, symmetric eight-bit
tensors and scalar powers-of-two scales. Fit ranges and select the rounding
rule and presence threshold on the same calibration half used above. The
remaining COCO images and Open Images are excluded from those choices.

| Model | Threshold | COCO holdout false positives / recall | Open Images false positives / recall |
| --- | ---: | ---: | ---: |
| NanoDet int8, ONNX reference | 0.439 | 4/200 / 74.5% | 2/100 / 48.0% |
| NanoDet int8, ESP-DL reference | 0.439 | 4/200 / 73.5% | 1/100 / 43.0% |

The native fixture executed all 73 convolutions and the full remaining
graph using the existing ESP-DL kernels. For one frozen image, all 235,200
classification and box output values matched the vendor reference. The
untiled graph requires 1,228,800 bytes of activation storage and 282,976
bytes of aligned parameters, both allocated in PSRAM.

| Physical CamS3 measurement | PICO product | NanoDet fixed-input fixture |
| --- | ---: | ---: |
| Decoded video FPS | 24.95 | 24.74 |
| Measured detector time | 1.06 s (complete call, median) | 3.77 s (graph only, median; 3.66–4.06 s) |
| Allocated heap | 2,474,600 B | 3,274,496 B |

Keep PICO. The int8 candidate reduced false positives compared with PICO at the same
5% calibration budget, but the current
native graph is too slow for the existing observation cadence. The fixture
ran a repeated frozen tensor in the camera's existing detector worker.
A live NanoDet preprocessing and decoding path and labeled home-camera
sequences would be needed to establish false alerts per camera-hour.
The [qualification results](../tests/detection/results/2027-01-01-nanodet-int8.json)
include model hashes, fixed-threshold localization and the measured resource
breakdown. Reproduce the host comparison using
[the int8 evaluator](../tests/detection/evaluate_nanodet_int8.py) and
[ESP-DL exporter](../tests/detection/export_nanodet_espdl.py). These tools
run on the development host and add no firmware dependencies. The evaluator
accepts `--fetch` to restore the hash-checked images. Install
`tests/detection/requirements-alternatives.txt` in a Python 3.12 environment.
For the vendor export, install `requirements-espdl.txt` with
`python -m pip install --no-deps --target <exporter-dir> -r tests/detection/requirements-espdl.txt`
and add the exporter directory to `PYTHONPATH`, preserving the host reference
ONNX version in its own environment.

<a id="camera-detector-alternatives-artifacts-and-licensing"></a>
<a id="camera-detector-alternatives-reproduction"></a>

<span id="camera-detector-alternatives-evidence-and-reproduction"></span>

### Evidence and reproduction

- [Pinned models and exports](../tests/detection/alternatives.json) and [numeric evidence](../tests/detection/results/2026-10-22-alternatives/): per-image scores, timing distributions and environment/source records.
- [Original screening report](history/detector-screening-study.md): fetch/evaluation commands, independent engine checks and recorded license provenance. Public-project Apache 2.0 labels do not cover every generated SDK file; no exported SDK or model was adopted by this screen.
- [PICO reference qualification](camera-pico-qualification.md) and [device pipeline performance](camera-performance.md#pico-performance).

Images were evaluated locally. Public evidence contains numeric results and hashes; dataset images, credentials and runtime logs remain private.
