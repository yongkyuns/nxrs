# Person detection

This Rust service adds bounded inference scheduling and person-presence events
to `app/home-cam`. The detector API, models, image preprocessing and native
compute implementations belong to [`hal/detector`](../../hal/detector/README.md).
Applications acquire `detector::open(Config)` and never import a platform SDK.
The detection session owns frame admission, its worker, expiry, temporal
confirmation, event history and publication. Its snapshot exposes presence,
events and bounded person boxes from providers that report localization.

The product profile chooses its detector model and worker budget. The firmware
frontend includes the required model dependencies automatically; the default
camera-stream profile supplies PICO. This service has no model features or model
facade. Model choice does not add branches to this service or the camera app.
See the HAL guide for model/SDK provenance, licenses and build prerequisites.

The [PICO performance qualification](../../docs/camera-performance.md#pico-performance)
records stage timings and achieved concurrent rates. The product factory supplies
a 750 ms PICO sampling budget; the service does not infer it from platform or
model identity. The [original PICO report](../../docs/camera-pico-qualification.md)
retains the earlier image/budget measurements and paired accuracy. PICO recall
is 89.75% on the VWW sample and 67% on the
separate any-person Open Images sample; it also produces more false positives
at the existing threshold. The [VWW baseline report](../../docs/camera-detection-qualification.md)
preserves the original model's distinct measurements. Neither sample establishes
night/IR reliability or temporal alarm accuracy. Higher input limits do not
promise real-time performance for those resolutions.

## Integration and ownership

The app attaches a `person_detection::Session` before starting capture.
Product wiring supplies the frame capacity, sample interval, stack budget,
alert policy and model initializer.

```rust,ignore
use person_detection::{Policy, Session, WorkerOptions};

let detection = Session::start(
    WorkerOptions {
        frame_capacity: 153_600,
        sample_interval_ms: 2_000,
        stack_bytes: 512 * 1024,
    },
    Policy::default(),
    || detector::open(detector::Config::default()).map_err(Into::into),
)?;
camera.attach_detection(detection)?;
camera.start(320, 240)?;
// The existing owner continues calling camera.poll(now_ms, online).
// camera.detection().unwrap().snapshot() exposes typed state and recent events.
```

Home-cam passes JPEGs with their source frame identity to the session and
forwards its encoded metadata. Gateways use `person_detection::wire` with
default features disabled to build only the [versioned protocol](../../docs/camera-detection-delivery.md).

One preallocated JPEG buffer moves from producer to inference to completion and
back. A slow model cannot accumulate queued frames, allocate on offers, or retain
a borrowed camera frame. The camera owner only performs a bounded copy and
nonblocking mailbox transfers. Decode/inference runs on one separate worker;
no decoder thread pool is enabled. Inference continues offline. Video remains
independent of model errors. Stop closes admission and joins before dropping
model/buffer storage; a failed worker cannot report clean shutdown. Attach a
fresh detection session before restarting.

The fixture supplies an explicit sampling budget and a lower-priority worker
(90 versus the camera owner's 100). This uses one native scheduler call under
`tests/`, because Rust std has no priority setter. No HAL behavior moves to C,
and no platform flags enter inference, transport or alert algorithms.

The owner uses `Mutex::try_lock` to transfer a complete job/result and immediately
skips contention. The worker sleeps on a condition variable and executes the
model outside the lock. A bounded channel's `try_recv` can spin on a partially
published slot; on a fixed-priority RTOS that can starve the lower-priority
producer. The mailbox avoids that publication window. Startup acknowledgement
and explicit stop may wait; capture poll/admission do not wait for the worker.

## Inputs, state and bounds

- Baseline/sequential 8-bit JPEG, grayscale or RGB, at most 640×480 and 153,600
  encoded bytes. Mismatched dimensions, progressive/CMYK inputs, invalid markers
  and decoder errors are rejected. The output-size limit is explicit; input
  metadata also stays bounded by encoded size. Decoder scratch allocations are
  additional to the persistent JPEG/worker stack and are measured on device.
- Full-resolution RGB decoding followed by pixel-center bilinear resize preserves the
  entire frame as RGB. The HAL reports its model dimensions: 96×96 for VWW or
  224×224 for PICO. There is no crop, orientation guess or letterbox. Model
  quantization and optional box decoding stay inside the detector HAL.
- Localized providers confirm presence from accepted objects: two observations
  with boxes enter `Person`; two empty observations enter `Clear`. Rejected raw
  peaks remain diagnostic scores and cannot preserve an old positive state.
  The optional product minimum box score filters accepted objects before
  publication and presence confirmation. The truncation flag still describes
  the detector output before that filtering.
  Presence-only providers use entry score 500/1000 and leave score 300/1000,
  with two confirming observations; middle-band scores preserve their state.
  Scores are model outputs, not calibrated intrusion probabilities.
- Results expire after five seconds; confirmation samples may be at most four
  seconds apart. Future/backwards/repeated metadata is rejected. Failure,
  expiry and startup are `Unavailable`, distinct from `Clear` and `Person`.
- The session retains eight typed events (`PersonEntered`, `PersonLeft`,
  `Unavailable`) with monotonically increasing IDs and a total event count.
  Consumers can detect overwritten history. IDs are per composition instance;
  consumers retaining history across restart also need an owner-supplied session
  identity. Event times use the owner clock,
  not UTC. No notification or recording is delivered implicitly.

Consecutive observations provide debounce, not an independence assumption:
correlated false positives can persist. Static-image classification does not
establish temporal event recall or false alarms per hour. A stopped camera feed
or failed detector must never be interpreted as proof that a scene is clear.

## Reproduce the checks

```sh
cargo test --locked -p detector -p person-detection -p home-cam \
  --features detector/person-model
cargo clippy --locked -p detector -p person-detection -p home-cam \
  --all-targets --features detector/person-model -- -D warnings
python3 tools/check-architecture.py
python3 -m unittest discover -s tests/host -p test_architecture.py
python3 -m unittest discover -s tests/host -p test_detection_qualification.py
python3 tests/detection/check_padding_control.py
```

The padding negative control reverses the actual runtime patch in an isolated
copy and requires the real SAME-padding regression to fail. Reference-image
tests also execute the selected model. The unmodified MicroFlow 0.1.3 runtime
uses centered padding for stride-two/even inputs, changing model semantics.
[The small source capsule and patch ledger](../../upstream/microflow/README.md)
keep the correction reproducible without editing a registry cache.

## Dataset evaluation

Use an isolated Python environment with
[reference requirements](../../tests/detection/requirements-reference.txt).
Download evaluation images into a new private directory outside the checkout:

```sh
python3 tests/detection/prepare.py --out /private/tmp/vww-evaluation --count 800 \
  --exclude-dataset tests/detection/results/2026-10-21/exploratory-exclusions.json
cargo run --release --locked -p detector --features person-model \
  --example evaluate-vww -- /private/tmp/vww-evaluation/manifest.tsv \
  /private/tmp/vww-reference-pixels > /private/tmp/vww-scores.tsv
python3 tests/detection/report.py \
  --dataset /private/tmp/vww-evaluation/dataset.json \
  --scores /private/tmp/vww-scores.tsv --out /private/tmp/vww-report.json \
  --reference-pixels /private/tmp/vww-reference-pixels \
  --model hal/detector/models/person_detect.tflite
```

Selection ranks images by SHA-256 of `nxrs-vww-v1:IMAGE_ID`, separately per
class. Labels follow the official Visual Wake Words converter: a person's
COCO **annotated object area** must exceed 0.5% of image area. Bounding-box
rectangle area is different and must not be substituted. `--exclude-dataset`
excludes every exploratory image ID from a later holdout; `--skip-per-class`
selects later ranks. Manifests retain IDs, original licenses and source/prepared
image hashes. No images are redistributed by this repository. Input images are
converted to camera-equivalent 320×240 baseline JPEG quality 81 before running
the actual Rust preprocessing and model.

The report includes confusion counts, precision/recall, Wilson intervals,
ROC AUC and latency. Optional TensorFlow Lite comparison uses every exact
Rust-preprocessed RGB input, rather than a separate approximate Python resize.
The frozen model/500 threshold is evaluated independently of model selection.
These are sample results, not full COCO/VWW benchmark certification. Model
training membership cannot be independently established from the published
weights; scene distribution, tiny/distant people, lighting and JPEG quality can
change performance. Host latency does not establish MCU latency or video FPS.

For the second, distinct labeling task, prepare the Open Images sample with:

```sh
python3 tests/detection/prepare_open_images.py \
  --out /private/tmp/open-images-evaluation --count 200
```

Use its `manifest.tsv` and `dataset.json` with the same evaluator/report commands.
Metadata hashes, explicit human-positive/negative labels, rotation-zero filtering
and per-photo attribution make selection reproducible. This task includes any
visible person, unlike VWW's minimum annotated object area; keep its metrics
separate. Prepared JPEG hashes depend on the recorded Pillow/codec environment.

## Physical qualification

Follow the verified-device and private-credential procedures in the
[stream fixture](../../tests/nuttx-std/stream/README.md), including a backup before
flashing. Build with `bash tests/nuttx-std/stream/build.sh --platform esp32s3-camera-stream-vww`.
The streaming command defaults to inference enabled in that build; its final
`no-detection` argument provides a same-binary control.

The existing host runner accepts `--no-detection` for that control, or
`--require-detection` to require independent on-device model smoke scores,
successful fresh inference, resource telemetry, decoded video and clean worker/
camera/Wi-Fi shutdown. It records video FPS independently of inference counts
and wall latency. The selected PICO image supplies a 128 KiB stack (VWW retains 512 KiB) and one
153,600-byte JPEG capacity for inference; actual decoder/allocator/RTOS usage
is additional. This is a PSRAM product profile, not a tiny-SRAM qualification.

Detection results remain available through the typed Rust API and local telemetry.
The application also publishes the versioned metadata protocol alongside its
opt-in HTTP video stream. The gateway authenticates publication and camera-scoped
SSE subscriptions; iOS displays fresh confirmed person status and frame-matched
boxes carried through the H.264 stream. See
[delivery, schema, bounds and qualification](../../docs/camera-detection-delivery.md).
Missing or stale frame mappings suppress boxes and expire locally.
Outdoor/night reliability, durable alert history and phone notifications remain
separate work. The camera HTTP link retains its documented trusted-LAN constraints.

The [public pretrained alternative screen](../../docs/camera-performance.md#camera-detector-alternatives)
compares two FOMO checkpoints (float32/int8) and NanoDet-m-0.5x on the same frozen
corpora. It preserves PICO as the default and distinguishes host screening from
physical device qualification.
