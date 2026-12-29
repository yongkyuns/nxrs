# Portable service composition

The same scenario can find regressions across several execution environments.
For camera recording and monitoring, a shared scenario also makes it clear
which behavior belongs to the public contracts and which still needs target or
hardware qualification.

## Scope and status

This guide describes camera capture and its recording and packet-summary
qualification.
`tests/camera-support` supplies the small shared Recorder, Monitor and
`CameraProduct` composition used by native, NuttX and WASM tests. It is test
support, not a production application or runtime framework. The old `app/nxrs`
replay executable is retired; `app/home-cam` owns the home-monitoring product
and its integration tests.

The shared qualification composition and service contracts are `no_std` and
allocation-free. Deterministic scenarios execute natively and as WASM in
Node/Chromium. Native tests additionally exercise real disk and UDP I/O.
These do not establish physical capture, RTOS scheduling or radio behavior.

## Dependency direction

The qualification passes frames from a camera capture session to two fixture
adapters. Recording uses the media recording service. Packet summaries use an injected sink.

<figure class="architecture-art">
  <img src="assets/nxrs-service-dependencies.svg" alt="The camera test composition uses a capture session and fixture adapters for storage and packet delivery. Navigation services use IMU and GNSS capability contracts." loading="lazy">
  <figcaption>Arrows show dependencies. The camera composition is qualification support; production applications construct their own services. <a href="assets/nxrs-service-dependencies.svg">Open SVG</a>.</figcaption>
</figure>

Production apps and services depend on capability contracts, never on this test
helper. Native qualification explicitly constructs replay, recording and UDP
resources and transfers them into the capture session and the fixture adapters. Hardware acquisition
remains inside the owning capability HAL; test support does not select a
platform or construct native devices.

Selected images exclude unselected HAL provider implementations and their
exclusive Rust/C driver code; linker dead-code elimination is not the provider
selection mechanism.

`tests/portable` is the shared scenario runner, using explicit capability-local mocks.
Mock storage and transport use host vectors with configured maximum record/packet
counts. Device scripts and test oracle allocations belong only to the test
harness, not production services.

## Qualification workflows request capabilities, not platforms

Recorder composes `Frames + Recordings`. Monitor composes `Frames + Telemetry`.
These workflows operate through the traits and can be tested separately or
wired together inside the test composition. They cannot start/stop the camera
through `Frames`.

`CameraProduct` is one ordinary explicit constructor and tick function, not a
registry or mandatory framework. Both workflows read one capture session. Recording owns a storage handle and
the packet summary owns its sink.
Scenarios can omit Monitor or substitute a frame provider. Product apps
compose their own services; this helper is not part of their dependency graph.

The qualification setup uses these APIs.

```rust,ignore
// A qualification fixture supplies resources through the capability contracts.
let mut camera = camera::capture::Session::<_, 65536, 2, _>::with_buffers(
    platform_camera, history_buffers, staging_buffer,
)?;
let mut recordings = RecordingService::new(platform_storage);
let mut telemetry = TelemetryService::new(platform_transport);
let mut recorder = Recorder::default();
let mut monitor = Monitor::default();

let actual = camera.start(requested)?;
recorder.start(&camera)?;
monitor.start(&camera)?;

// Tests supply explicit times and can retry consumers independently.
let capture_result = camera.poll(clock.now_ms());
let recording_result = recorder.step(&camera, &mut recordings);
let monitor_result = monitor.step(&camera, &mut telemetry);
// Handle all three results; one error must not skip an independent workflow.
```

This construction belongs to qualification. Product service wiring stays in
handwritten app code; it is not a platform launcher or generated service graph.

The actual negotiated camera format is exposed; unsupported/invalid formats
are rejected rather than reported as successful configurations. This is a
single-source stream per Frames port. Cursors are sequence positions, not
handles: reconnecting a consumer workflow to a different logical stream requires
stopping and starting that consumer. A stopped/restarted camera retains its
sequence counter.

## Ownership, buffers and backpressure

The capture session owns one device, a fixed history, and one private staging buffer.
Payload capacity is `(history + 1) * frame_capacity`, plus metadata. No frame
allocation or deep cloning occurs in the portable path. Failed/pending reads
may overwrite staging but cannot corrupt published data. Actual byte lengths,
negotiated format and monotonic timestamps are checked before publication.

A returned frame borrows its session, so Rust prevents capture/teardown while
that view is still in use. Frames do not escape into unbounded application
queues. This is NOT a general DMA zero-copy lease pool. Large pools need static
or otherwise explicitly budgeted placement, not an oversized thread stack.

Each consumer workflow has its own cursor. A full history overwrites the oldest
frame; slow readers report exact sequence gaps, while a fast peer keeps progressing.
Each consumer processes at most one frame per step. Failed sink acceptance leaves
its cursor unchanged. A retry that outlives retained history sees a gap.

Storage and transport adapters must honor atomic local acceptance: Err accepts
nothing. Do not wrap partial writes with this interface without buffering or
commit semantics. Transport success is local acceptance, not a remote delivery
or exactly-once networking guarantee.

The native recording adapter now implements its cross-thread boundary with a
fixed startup-allocated pool. Queue capacity is reserved before the borrowed
frame is copied; a full queue therefore returns Busy without allocating/copying
a payload. Each accepted record owns one preallocated buffer until the writer
completes or discards it after a sticky error, then that buffer returns to the
pool. This is specific to the recording path and does not introduce a generic
lease pool into portable services.

Slow blocking HAL calls must not run unbounded on the shared owner; use a
bounded worker/timeout adapter.

## Lifecycle

Stopping a workflow does not imply device stop. Recorder first becomes Stopping,
accepts no new frames, and flushes previously accepted records. It does not drain
unread history. Failed flush remains retryable. Monitor stops independently.
The app's coordinated shutdown stops its workflows and services; no other app
remains running on the MCU.

Only the app's composition owner stops the camera. Failed device cleanup remains
StopPending: publication is hidden, new capture/start is rejected, and the
owner retains the device for retry. Invalid format negotiation also rolls back
through that cleanup path. App shutdown attempts all cleanup operations,
not just those before the first error. Callers must complete explicit shutdown;
this slice does not claim reliable hardware cleanup from an infallible Drop.
For native recording, successful flush is the app-visible commit guarantee;
`FileRecorder::finish()` is the explicit blocking worker-join operation, while
Drop only closes submission and detaches.

## Execution adapters

The portable code does not impose threads or async. The example owner can run
on a native/RTOS thread, and a browser can drive the same step functions from
callbacks. The native harness exercises bounded command/reply channels,
shutdown acknowledgement and worker joining. It does not implement isolated
processes or independently scheduled per-workflow/service workers. Future
message passing connects execution owners within the selected app, not apps to
one another. One app does not require all its services to share one thread.

The target main explicitly starts the loops/threads it needs. Prefer ordinary
std threads and bounded channels on NuttX/native and the selected pthread-enabled
Emscripten browser profile. The separate
[browser thread probe](https://github.com/yongkyuns/nxrs/actions/runs/36274987242)
passed in actual Chrome and Safari at `7511b1c`; the roadmap records its exact
scope. This does not migrate the current production services or qualify browser I/O.
No custom thread API, mandatory cooperative executor, generic actor framework,
universal service trait or prescribed runtime package split is needed.

Browser HAL callbacks must run on a responsive context and deliver bounded
completions to the waiting Rust owner. Do not expect a callback queued on a
worker to execute while that worker is stuck inside a synchronous Rust loop.
Never block the browser UI thread waiting for a worker that needs UI proxying.
Keep such platform-specific I/O handling inside HAL/target support. The existing
threadless WASM mock tests remain useful; they are not the chosen threaded profile.

HAL poll functions must return promptly (Pending when no data is ready).
`Camera::next_poll_at_ms()` lets a timer-driven provider advertise the earliest
owner-clock time at which another poll may make useful progress. The native
replay provider uses this to eliminate blanket 1 ms polling. None means no
time-based retry is advertised; a future interrupt/callback-driven provider must
supply an actual readiness wakeup rather than forcing a fake periodic timer.

Existing blocking drivers need a platform-specific worker or bounded timeout
adapter; this is not solved by putting `async` on a blocking function. Device
completion and wakeup logic remain behind the HAL, and clocks are injected in
a single monotonic domain. Browser mocks exercise no actual browser camera.

The simpler design still requires explicit queue limits, overload behavior,
readiness, shutdown and ownership across threads. Small messages can be copied;
large cross-thread payloads need owned buffers. Native recording now demonstrates
the intended narrow pattern: preallocate the selected path's buffers, reserve
capacity before copying, transfer one buffer to the worker, and recycle it on
completion. A generic lease pool, request-ID protocol or subscription system is
not required unless another concrete use needs it.

## Running and CI

The root toolchain is pinned to Rust 1.100.0. Current portable commands are:

```sh
NXRS_PLATFORM=mock cargo +1.100.0 test --locked -p nxrs-simulator
NXRS_PLATFORM=mock cargo +1.100.0 run --locked -p nxrs-simulator
rustup target add --toolchain 1.100.0 thumbv6m-none-eabi wasm32-unknown-unknown
cargo +1.100.0 check --locked -p nxrs-camera-test-support --target thumbv6m-none-eabi
NXRS_PLATFORM=mock cargo +1.100.0 build --locked --release --lib -p nxrs-simulator --target wasm32-unknown-unknown
node tests/browser/run-wasm-scenarios.mjs target/wasm32-unknown-unknown/release/nxrs_simulator.wasm
```

For real browser execution install `playwright@1.56.1`, run
`npx playwright install chromium`, and add `--browser` to the Node command.

`.github/workflows/portable.yml` runs native tests on Linux/macOS/Windows,
compiles the production crates for Cortex-M0, and executes the shared Rust
assertions inside Node and a real headless Chromium page. These are application
and HAL-contract qualifications, not MCU emulation or hardware validation.
The browser runner reads scenario names/count from WASM itself and fails on
any trap, failed assertion, invalid registry or missing scenario execution.

The suite covers fan-out, independent/standalone compositions, slow consumers,
atomic retries, full storage, start/stop/flush failures, actual format
negotiation, malformed metadata, staging isolation, clock regression, repeated
lifecycles and deterministic interleavings checked against a separate history
model. Existing Linux/NuttX build checks remain intact. The new normal-main
NuttX/std and app-entry gates remain implementation work.

## Hardware integration

Native and NuttX adapters now live under `hal/native` and `hal/nuttx`. Physical
camera/radio integration and a possible Zephyr adapter remain separate work;
do not expose unsafe global state as safe shared services.
Qualify real negotiated formats, bounded latency, stop/restart, buffers and
error/partial-write behavior with the same contract tests plus hardware tests.
Route firmware entry points through the selected app's construction. OS selection
is a backend decision; it must not fork application policy or scenario behavior.

<span id="native-backend-native-backend-qualification"></span>
<span id="native-backend"></span>

## Native backend tests


A developer can exercise camera replay, recording, and packet handling on a computer before adding a camera or board. The `tests/native` fixture uses the public replay and recording APIs with real files, and exercises UDP through Rust’s standard library. Its small composition in `tests/camera-support` also serves portable and NuttX qualification. Use target or physical tests for behavior that depends on a device, scheduler, or radio.

The former `app/nxrs` replay CLI is retired. `app/home-cam` owns product-level camera integration and its tests.

<span id="native-backend-implemented-adapters"></span>

### Implemented adapters

- `ReplayCamera` reads a bounded packed Gray8/RGB565/YUYV file during setup. After
  setup it performs bounded in-memory capture with a configurable virtual frame
  period. Timestamps describe the replay schedule, not original exposure time.
  EOF stays pending; stop/start restarts the input. This is not a live camera.
- `FileRecorder` owns a bounded submission queue and a separate filesystem
  worker. `append` success means local QUEUE acceptance, not a committed record.
  `flush` is a nonblocking FIFO barrier: Busy requires retry, success confirms
  that all prior accepted records were committed. Async commit errors are
  sticky and reported by flush/finish; later queued records are discarded and
  never falsely reported as persisted. Recovery starts a new session.
- `UdpTransport` owns a nonblocking socket and sends one datagram per summary.
  Bind/connect use numeric addresses. Success is local submission only.

Replay, recording and UDP are additive Cargo features, independent of hardware
profile admission. Qualification enables them directly; core-only test support
enables none. Tests supply explicit camera times instead of wall-clock sleeps.

The filesystem worker boundary copies borrowed payloads into a startup-allocated
owned buffer only after it has reserved queue capacity. For queue capacity N,
exactly N+1 payload buffers exist: N may wait while one is owned by the writer.
A full queue therefore returns Busy before payload copy or allocation, and each
completed/discarded record returns its buffer to the pool. This is not a
zero-copy/DMA pipeline. Accepted-record quota bounds per-session disk growth.
The portable camera history remains separate.

<span id="native-backend-recording-commit-semantics"></span>

### Recording commit semantics

A session is a newly created exclusive directory; existing paths are refused.
One `.rcam` file stores each record. The worker writes an exclusive `.part`
file, synchronizes its data, closes it, then publishes a non-replacing hard
link to the committed filename. Existing committed files are never replaced.
Failures before publication do not create a committed record. Failure to clean
up a temporary link after publication does not retract or duplicate acceptance.
Readers enumerate only `.rcam` files; interrupted sessions can retain `.part`.

This requires a trusted local filesystem with hard-link support. It does NOT
claim transactional behavior under remote filesystem failures, crash recovery,
power-loss directory durability, protection from another local writer modifying
the directory, or payload corruption detection. File sync is not directory sync.
Workers cannot forcibly cancel a stuck OS filesystem call. Explicit `finish()`
closes submission, drains, and joins, so it may block and should only be used
where waiting for OS I/O is acceptable. `flush()` remains the nonblocking
commit barrier available to consumers. `Drop` closes submission and detaches rather
than joining; it cannot report completion/errors and must not be treated as a
substitute for flush/finish.

Version-1 records have a 40-byte little-endian header followed by exactly len
payload bytes: magic `RCAMREC1` (8), width (u16), height (u16), format (u8;
Gray8=0/Rgb565=1/Jpeg=2/Yuyv=3), reserved zero (3), sequence (u64), timestamp_ms (u64),
len (u64). The reader validates metadata, input length and an allocation limit.
The camera qualification's packet summary uses its existing 28-byte encoding.

<span id="native-backend-pipeline-evidence"></span>

### Pipeline evidence

Run all native tests under unset, mock and host profiles:

```sh
RUSTUP_TOOLCHAIN=1.100.0 python3 tests/native/qualify.py
```

For one profile, use `cargo test --locked -p nxrs-native-integration` directly.
The composition test reads a real packed file and independently checks raw
record headers, payloads, sequence IDs, timestamps and actual loopback UDP
checksums without the production record decoder. It stops/restarts recording
while telemetry continues. Small-stack tests retain heap and borrowed-buffer
coverage. CI runs these on Linux, macOS and Windows, alongside portable
scenarios, core-only compilation and Node/Chromium WASM execution.

Tests also cover gated queue saturation without timing races, fixed-pool buffer
reuse, commit/partial-write failures, FIFO flush barriers, explicit finish versus
nonblocking Drop, record quotas, existing-path protection, malformed recordings,
replay timing/restart and independently owned sockets.
These are host OS/backend tests, not physical camera, embedded driver, DMA or
radio qualification.

<span id="nuttx-storage-nuttx-storage-failure-qualification"></span>
<span id="nuttx-storage"></span>

## NuttX storage failure tests


A recorder needs a defined outcome when the filesystem accepts only part of a write or reports a flush failure. This historical target suite exercises those cases with the legacy `FileStorage`, `RecordingService`, and `Recorder` in NuttX sim and ESP32-S3 QEMU.

The tests use real NuttX VFS/tmpfs files and inject failure in the test-local bridge. Production storage uses the shared Rust writer described below. The legacy fixture lives in `tests/nuttx/src/qualification/storage.rs`, `tests/nuttx/c/storage_fault.c`, and `tests/host/nuttx_storage_checks.py`.

The test build interposes only the test-local C bridge's write, seek, truncate,
flush and file-create symbols. Successful calls still operate on real NuttX
VFS/tmpfs files. Injection is scoped by owning pthread and exact descriptor;
other descriptors and other threads pass through. Fault state is not compiled
into production applications/services or ordinary builds of the C bridge.
This suite preserves the legacy adapter for comparison. Production NuttX
storage now uses ordinary Rust std files and the shared Rust writer under
`service/media-recording/src/file.rs`; host-injected Rust tests exercise its
rollback and sticky-poison behavior. This historical target suite does not
qualify that new path. The existing close-ownership fixture remains independent.

The ordinary-std integration entry now also runs
`tests/nuttx/src/qualification/std_storage.rs`. It exercises the production Rust
writer's exclusive create, append, sync, independently decoded records, and the
std truncate/seek facilities needed for rollback. The new probe needs target
execution; its presence is not a claim that this change has already passed
NuttX runtime or physical-storage qualification.

<span id="nuttx-storage-cases"></span>

### Cases

Each case first commits record 1, then exercises record 2 with a two-record
capacity. Eight cases cover EINTR plus short writes; ENOSPC inside the header;
EIO inside the payload; a zero-progress write; initial SEEK_END failure;
failed rollback truncation; failed rollback repositioning; and an fsync error
followed by a successful flush retry.

Recoverable append errors must preserve every byte of record 1 and restore the
writer offset. They must not advance Recorder's cursor or consume FileStorage
capacity. Retry must accept exactly record 2, and a further step must be idle.
The flush case leaves Recorder in Stopping: new frames and restart are rejected
until flush succeeds, without rewriting an already accepted record.

Failed rollback is different. FileStorage must permanently reject further
append/flush operations without making more storage calls. If truncation fails,
the test explicitly observes the incomplete record left in the file; it does
NOT claim rollback succeeded. If only repositioning fails, the file is shorter
than the writer offset, and the adapter must still remain poisoned. Both cases
must be escalated rather than retried as recoverable or reported as clean stop.

<span id="nuttx-storage-evidence-and-negative-controls"></span>

### Evidence and negative controls

A C checker reopens every actual file and checks its full bytes, EOF and writer
offset before and after retry. Syscall counters witness the injected point,
real partial progress, rollback, flush retries, and no operations after poison.
A separate Python oracle constructs expected records independently, including
64-bit timestamps, and requires exact byte/counter evidence for all eight cases.
Missing, duplicate and corrupt transcripts are rejected.

After the Rust object is dropped, C verifies that its descriptor is closed.
It then corrupts the actual file, requires its byte verifier to reject that
corruption, restores the byte, verifies again, and removes the file. Each
same-kernel invocation repeats all eight cases, so leftover state or files
cannot be hidden by rebooting between tests. The prior ABI, close-reuse,
preemption, recording/monitoring and target UDP tests remain required.

<span id="nuttx-storage-limits"></span>

### Limits

These are injected syscall failures above a real volatile filesystem, not
natural media failures or a custom failing filesystem driver. They verify the
bounded synchronous adapter's software response, not crash/power-loss atomicity,
persistence, physical storage, real-time deadlines or a threaded storage worker.
Partial/poisoned files are deliberately inspected as invalid output, not
published as accepted records. A terminal error still requires supervisory
handling. Actual hardware remains a separate qualification step.
