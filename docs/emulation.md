# Firmware emulation and browser execution

Choose the execution level according to the hardware boundary that needs testing.
Read the [device emulation guide](../website/guide/emulation.md) for the comparison
with capability-level mocks and physical-device tests. The procedures below
cover the actual firmware emulator and browser runtime paths.

<span id="nuttx-sim-nuttx-simulator-qualification"></span>

## NuttX SIM


NuttX `sim` runs the kernel as a host process. Nxrs has a native Apple Silicon
tracker test using Rust `std`, and a separate Linux x86-64 compatibility fixture
for camera, recording and monitoring. The browser Motion Tracker also runs
the NuttX kernel and Rust standard library compiled to WebAssembly. See the
[emulation guide](../website/guide/emulation.md) for the coverage of each
execution environment.

<span id="nuttx-sim-native-tracker-on-apple-silicon"></span>

### Native tracker on Apple Silicon

The `nuttx-sim-tracker` profile builds the ordinary `motion_tracker` application
and NuttX-side Rust standard library. The test registers the same BMI270 I²C
fixture as ESP32-S3 QEMU and attaches the same scripted UBX receiver to a
simulated NuttX UART through a temporary host pseudoterminal. The
`Native NuttX tracker (Apple Silicon)` CI job runs these cases in one boot:

- GNSS fixes pause and resume while both IMUs keep reporting.
- The primary IMU fails after reporting live data. The secondary IMU and GNSS
  keep reporting, and the faulted run exits with an error.
- A stalled display transfer fills the tracker inbox. USB diagnostics report
  the drops, and fresh samples resume for both IMUs and GNSS.
- A final healthy launch verifies release of the devices. Every run checks
  restoration of the GNSS receiver's original update rate.

Use Xcode command-line tools, GNU Make and GNU sed (as `make` and `sed` on
`PATH`), `kconfig-tweak` from NuttX's `kconfig-frontends`, CMake, `flock`,
`genromfs`, and Python 3.11 or later with `kconfiglib` and `lief`.
Install `nightly-2026-11-26` with `rust-src`, and provide the pinned Mbed TLS
archive at `target/mbedtls-4.3.0.tar.bz2` or with `NXRS_TLS_ARCHIVE`.
See the [Mbed TLS source pin](../upstream/mbedtls/source.json) for the download.

```sh
python3 tests/nuttx-std/tracker-sim/native.py --build-dir target/nuttx-sim-tracker
```

The profile extends the common native SIM target and shares the tracker’s real sensor declarations. A fixture overlay binds the UART and I²C models. The runner invokes the ordinary build and also accepts an existing image. The build checks the native Rust/C ABI and confirms application imports such as
POSIX I/O, polling and pthreads resolve inside NuttX. Use the ESP32-S3 QEMU
scenario for target-specific execution and hardware for physical timing.

<span id="nuttx-sim-webassembly-sim"></span>

### WebAssembly SIM

The browser Motion Tracker fixture runs the unchanged application, Rust
standard library and NuttX kernel on a single simulated CPU. Its clock
advances at idle through the next scheduled device or timer event. The
tracker's recorded IMU and GNSS sessions supply the original sample sequence.
Native display, touch, settings and BLE device interfaces use the shared device
models and browser peers.

The [WebAssembly SIM port](../tests/browser/nuttx-sim/README.md) describes the separate
SIM target and toolchain. The [tracker build and verification](../tests/browser/tracker-demo/README.md#build-the-recorded-drive)
record the complete dashboard replay measurements. Physical memory layout, multicore preemption and peripheral
interrupt timing require their own qualification.

<span id="nuttx-sim-linux-x86-64-compatibility-fixture"></span>

### Linux x86-64 compatibility fixture

It boots a real NuttX sim kernel, exercises the same camera/recording/monitoring
behavior as the ESP32-S3 std integration, and independently checks target VFS,
UDP, descriptor lifetime and fault recovery. It is not `cargo run` on Linux
and its application calls resolve inside NuttX rather than escaping to host
libc.

<span id="nuttx-sim-architecture"></span>

### SIM device model

`tests/nuttx/src/app.rs` contains the behavior shared with the ESP32-S3 std
integration. The simulator enters that behavior through the temporary
`tests/nuttx/src/lib.rs` no_std/staticlib compatibility entry because the
current `ARCH_SIM` target is built as `x86_64-unknown-none`, not as a
qualified Rust/NuttX std target. Its clock/sleep compatibility helper therefore
lives under `tests/nuttx`; no production Clock trait or aggregate NuttX HAL is
kept for this fixture.

Camera and storage depend directly on their NuttX capability crates, the same
providers used by the ESP32 integration.
The old scalar UDP bridge is now test-local under `tests/nuttx/c` and
`tests/nuttx/src/transport.rs`; it is **not** a production HAL implementation.
Production NuttX UDP uses `std::net::UdpSocket`.

The synthetic camera in `tests/nuttx/c/runner.c` is a real registered NuttX
read device. Each open owns a NuttX pthread producer, mutex and semaphore, and
the producer is joined on close. Recording uses NuttX tmpfs. UDP traverses
NuttX IPv4 loopback; TAP, host usrsock and host sockets are disabled.

Linux simulator random devices use host
[`getrandom(GRND_NONBLOCK)`](https://man7.org/linux/man-pages/man2/getrandom.2.html) through the
named native `host_random` boundary. Each request admits at most 256 bytes;
unready/error results propagate without a seed or software fallback. This lets
NuttX select UDP ports while retaining fail-closed `arc4random_buf` behavior.
Simulator qualification does not establish physical entropy or device keys.

<span id="nuttx-sim-validation"></span>

### Validation

The compatibility fixture checks:

- unsupported-format cleanup;
- camera EOF and producer open/join counts;
- recording stop/restart while telemetry continues;
- exact record and packet bytes decoded independently in C/Python;
- descriptor-consumed close failures and exact FD reuse;
- storage write/truncate/seek/fsync fault handling and rollback poisoning;
- two complete invocations in one live NuttX kernel;
- deliberate target failure and corrupted-transcript rejection.

The simulator link gate inspects NuttX's renamed host-collision symbols and
relocations. Calls such as open/read/write/socket/pthread/clock must resolve
inside `nuttx.rel`; an unresolved host POSIX call fails qualification.

Recent trusted self-hosted runs, including **36373959027**, pass this
compatibility path after the ESP32 behavior was factored into shared Rust code.

<span id="nuttx-sim-build-and-run"></span>

### Build and run

```sh
sudo apt-get install bison flex gperf kconfig-frontends genromfs libncurses-dev zlib1g-dev
python3 -m pip install -c tools/build/nuttx/python-constraints.txt kconfiglib
rustup toolchain install 1.100.0 --profile minimal --component rust-src
rustup target add --toolchain 1.100.0 x86_64-unknown-none
git submodule update --init

bash tools/build-nuttx-sim.sh
python3 tests/host/test-nuttx-sim.py target/nuttx-sim/nuttx/nuttx
```

Rust core is rebuilt with the simulator's small/PIC code model via the scoped
`-Zbuild-std=core` path. No Rust std or host POSIX runtime is linked into this
fixture.

<span id="nuttx-sim-linux-fixture-qualification-boundary"></span>

### Linux fixture qualification boundary

The Linux fixture covers core-based execution. The full camera, storage and
Rust std UDP integration is qualified under ESP32-S3 QEMU.

The simulator remains useful because it cheaply exercises same-kernel reentry,
fault injection and target/host-link isolation. It can be removed later if those
properties are covered more directly by std-based target tests without relying
on host-backed simulator ABIs.

It does not emulate ESP32-S3 instructions, DMA, interrupts, radios or physical
sensor registers and establishes no hardware real-time or persistence guarantee.


<span id="nuttx-qemu-esp32-s3-qemu-qualification"></span>
<span id="nuttx-qemu"></span>

## ESP32-S3 QEMU


A portable unit test can check the recorder or packet format. An emulated firmware run also exercises Cargo startup, NuttX configuration, and the connections among capture, storage, and telemetry. The recorded ESP32-S3 QEMU test runs those components through an ordinary Rust `main()` under the patched NuttX `std` runtime.

The profile selects emulated resources. Physical camera, radio, and timing claims need separate hardware evidence. For a first emulated build, start with [Building for NuttX](../website/guide/firmware.md). The [device emulation guide](../website/guide/emulation.md) compares target-instruction execution with NuttX SIM and capability-level fixtures.

<a id="nuttx-qemu-current-result"></a>

<span id="nuttx-qemu-recorded-result"></span>

### Recorded result

Trusted self-hosted run **36375036817** passed at
`7e0c26a8a19c2ace54de2c172a5c5691965af754`.

The build passed:

- the normal Cargo binary and rustc-generated `main`/std startup path;
- the 47-observation baseline C/Rust ABI gate;
- the 42-observation IPv4 UDP/socket ABI gate for the exact Xtensa libc;
- final 32-bit Xtensa/NuttX link inspection;
- camera and storage NuttX providers;
- `std::net::UdpSocket` ownership, datagrams and loopback routing;
- target preemption, descriptor-lifetime and storage-fault controls.

The QEMU execution reached `RC_RUST_STD_MAIN BEGIN`, completed the product
scenario, printed `RC_RUST_STD_MAIN PASS`, returned cleanly to NSH, and passed
the independent record/UDP/ABI oracle. A separate injected-failure command was
rejected. Artifact **10950034289** has archive SHA-256
`886f1abf27994de1c7fe1968de9fe4ecbc07f6aad0b31458b3022738a39a1db6`.

<span id="nuttx-qemu-architecture"></span>

### QEMU device model

`tests/nuttx/src/main.rs` is the ordinary Rust std entry for this qualification.
It uses `std::time::Instant`, `std::thread::sleep`, and the production NuttX
std UDP provider. Shared product behavior lives in `tests/nuttx/src/app.rs` so
the temporary core-only simulator and the std image exercise the same
camera/recording/monitoring semantics.

The NuttX application Makefile consumes the partially linked Cargo binary and
renames only rustc's generated C-ABI `main` to `rc_rust_std_main`; the call
through `std::rt` is preserved. The C `runner.c` is now an external
qualification harness: it registers the synthetic camera, owns the independent
UDP receiver and file verifier, and invokes that generated std entry with normal
argc/argv. It is not a Rust application launcher or alternate service
implementation.

Camera and storage still use their narrow target C bridges because those
providers depend on configured NuttX driver/VFS structures and the existing
fault-injection fixtures. UDP does **not**: the std integration image excludes
the old test-local `transport.c`, and final-link inspection rejects
`rc_nx_udp_open` and `rc_nx_send`.

The socket gate is compiled from the exact C headers and exact rebuilt Rust
libc used by each image. Current SDK preparation uses pinned libc 0.2.191 on
Xtensa and RV32. Both source bindings are blob-pinned and receive the same private
`sockaddr_storage` alignment correction before qualification.

<span id="nuttx-qemu-coverage"></span>

### Coverage

The scenario checks unsupported camera-format cleanup, descriptor ownership,
target timing, four camera frames, recording stop/restart with uninterrupted
monitoring, three exact tmpfs records, four exact UDP summaries, storage rollback
faults, cleanup, and independent C decoding.

`EXAMPLES_NXRS_PREEMPTION` also requires a higher-priority FIFO task to
wake four times while a lower-priority CPU-bound task is runnable on single-core
NuttX. A scheduler-locked negative control must fail that progress condition.

The std runtime is invoked once per QEMU boot in this full integration test.
Repeated process-runtime entry in one flat NuttX address space is not claimed.
The older core-only x86 simulator deliberately retains its two-invocation cleanup
test; the separate ordinary-std lifecycle probe covers fresh-kernel std startup
and cleanup repeatedly.

<span id="nuttx-qemu-prepare-the-host-tools"></span>

### Prepare the host tools

Use the pinned ESP32-S3 compiler and emulator on Linux x86-64 or Apple Silicon
macOS. On x64 Windows, use WSL2 with Ubuntu 24.04 and follow the Linux steps
below. An Intel Mac can use an x86-64 Linux virtual machine. These commands
build NuttX firmware in a Unix environment and need no connected board.

<span id="nuttx-qemu-linux-including-windows-wsl2"></span>

#### Linux (including Windows WSL2)

If using Windows, install Ubuntu from PowerShell and start its WSL2 terminal.

```powershell
wsl --install -d Ubuntu-24.04
```

Keep the checkout and build files in the Linux home directory so Git
symlinks and Unix file permissions work normally. In the Ubuntu terminal,
install Rust with rustup and complete the
[Ubuntu prerequisites](../website/guide/firmware.md#prepare-ubuntu).

<span id="nuttx-qemu-apple-silicon-macos"></span>

#### Apple Silicon macOS

Install Xcode Command Line Tools (`xcode-select --install`), Rust with rustup
and the following Homebrew packages. The emulator uses Homebrew's native
shared libraries, and NuttX needs GNU make and sed.

```sh
brew install make gnu-sed gperf cmake ninja pkg-config xz python pixman libgcrypt sdl2-compat
git submodule update --init
python3 -m venv target/qemu-venv
source target/qemu-venv/bin/activate
python3 -m pip install -c tools/build/nuttx/python-constraints.txt kconfiglib esptool
bash tools/install-qemu-tools.sh
```

The installer verifies the Apple Silicon compiler and emulator archives and
builds the ROMFS creation tool in the local bundle. Run the firmware build and
QEMU commands from the checkout in a dedicated Bash shell, after sourcing
`target/qemu-tools/environment.sh` to select the bundled compiler and GNU tools.
The pinned Xtensa Rust distribution has no Intel macOS archive.

<span id="nuttx-qemu-reproduce-on-linux-x86-64"></span>

### Reproduce on Linux x86-64

After preparing the Linux tools, run:

```sh
git submodule update --init
bash tools/install-qemu-tools.sh
bash tools/build-nuttx-qemu.sh
source target/qemu-tools/environment.sh
python3 tests/host/test-nuttx-sim.py "$(command -v qemu-system-xtensa)" \
  --qemu-image target/nuttx-qemu/nuttx/nuttx.merged.bin \
  --log target/nuttx-qemu/console.log \
  --cycles 1 --require-std-main
```

The compiler, rust-src, GCC and QEMU archives are pinned and hash-verified. The
build uses the same private NuttX std fixes as the ordinary runtime
qualification; installed toolchains are not modified.

<span id="nuttx-qemu-tracker-device-simulation"></span>

### Tracker device simulation

The [tracker simulator](../tests/nuttx-std/tracker-sim/README.md) uses the same
NuttX/Rust build path with local device models and accelerated guest time.
It exercises the serial, I²C, SPI, touch, settings and IP driver paths.
The full motion tracker scenario also drives the app dashboard and pairs an
independent TLS client through NuttX GATT and an emulated HCI UART controller.

<span id="nuttx-qemu-limits"></span>

### Limits

Camera bytes are synthetic and storage is tmpfs. This does not qualify a physical
ESP32-S3 camera, DMA/cache coherency, Wi-Fi/BLE radio hardware, PSRAM, persistent storage,
hardware deadlines or electrical behavior. Loopback proves the target
network/std path, not a physical radio. The private std/libc corrections remain
scoped compatibility patches rather than a claim of stock upstream NuttX std
support.


<span id="browser-threads-browser-qualification-of-normal-rust-threads"></span>
<span id="browser-threads"></span>

## Rust threads in browser builds


This isolated probe uses an ordinary Cargo binary with handwritten `main()` and
only Rust std. Production app/service/HAL code is unchanged. No executor,
application host, thread wrapper, xtask or runtime framework is introduced.
The same current probe source is used for native, browser and NuttX qualification;
these targets still have separate SDKs and qualification boundaries.

<span id="browser-threads-extended-result-with-explicit-sdk-fix"></span>

### Extended result with explicit SDK fix

[Run 36287691860][extended] passed at
`72b9e9651486cda3e5a01f7f6de7bd0821e718f7`: native execution, the rebuilt WASM
artifact, actual Chrome 153.0.8010.52 and Safari 26.6.1 all passed. Each browser
completed three positive starts, the exit-7 case and the missing-isolation case.
Each positive start verified eight TLS destructors and 64 CPU-peer steps in
addition to all earlier channel/lifecycle assertions. UI heartbeat ticks were
Chrome 40/40/40 and Safari 28/28/29; these are not performance comparisons.

The SDK fix below was explicitly enabled. The two browsers used one artifact;
downloaded reports, source proof, patch evidence and hashes were independently
checked. Artifacts: probe `10921390965`, Chrome `10920764577`, Safari `10920847819`.
Extended probe SHA-256:
`fe79b69c06e8aaa421bc3e597b16957394a2f39de625bdbf629dc25620d71a61`.
WASM SHA-256:
`7c7ae02a92fad4311e4d188ab67932cc7a7d0c4eaf19ab55adea3b56ff632bda`.
This is not an unmodified-SDK pass. The earlier missing-destructor failure remains
recorded below; no runtime assertion was weakened to obtain the passing result.

<span id="browser-threads-initial-scoped-result-historical"></span>

### Initial scoped result (historical)

The initial Chrome and Safari prototype passed functional thread, queue and UI responsiveness checks. The later probe added tagged TLS destructor and atomic progress checks; the older result does not cover those lifecycle requirements.

[Original measurements and test details](https://github.com/yongkyuns/nxrs/blob/27043c54e2ef9cc38ffc76109df01768967257d8/docs/browser-threads.md#initial-scoped-result-historical).

<span id="browser-threads-stronger-lifecycle-check-and-sdk-defect"></span>

### Stronger lifecycle check and SDK defect

The expanded probe detected missing thread-local destructors in the pinned Emscripten std path. The private SDK experiment opts into the existing pthread-key cleanup guard for Emscripten with atomics. It applies a checked patch to a copied SDK and verifies the actual compiled source. The default retains upstream behavior; the workflow explicitly selects `BROWSER_STD_TLS_FIX=1`. Browser parallel progress does not prove single-core NuttX preemption.

[Original measurements and test details](https://github.com/yongkyuns/nxrs/blob/27043c54e2ef9cc38ffc76109df01768967257d8/docs/browser-threads.md#stronger-lifecycle-check-and-sdk-defect).

<span id="browser-threads-current-build-profile"></span>

### Current build profile

- Target `wasm32-unknown-emscripten`, isolated `nightly-2026-11-26` and rust-src.
- [Emscripten 7.0.1](https://github.com/emscripten-core/emscripten/releases/tag/7.0.1);
  emsdk release commit `a7c808831a666cc903fedb906c171a718cd97341`.
- Rebuilt std/panic_abort with matching atomics/pthreads; do not mix an unrelated
  prebuilt std with differently configured Emscripten libraries.
- `PROXY_TO_PTHREAD=1` runs handwritten main on a worker. Four precreated workers
  include main; the probe needs at most three simultaneously. UI-thread blocking
  is forbidden. This is target startup support, not another app composition root.
- Fixed 64 MiB WASM memory, no growth, aborting panic and runtime assertions.
- COOP `same-origin`, COEP `require-corp`; the harness serves loopback HTTP.
  Production hosting requires a suitable secure context and compatible resources.
- The extended lifecycle experiment explicitly opts into the SDK patch above.

The recorded browser runs above used the earlier compiler and Emscripten 4.0.15.
They remain historical evidence for those exact artifacts. The current SDK pair
requires fresh Chrome and Safari execution through the same workflow and oracles;
successful compilation alone does not renew those runtime results.

The older compiler first failed on `crt1_proxy_main.o: undefined symbol: main`.
The selected compiler contains the [upstream entry-name fix][entry-fix], preserving
normal main without a custom C wrapper. That upstream fix is separate from the
experimental TLS guard patch.

<span id="browser-threads-required-observations"></span>

### Required observations

Three fresh positive browser starts must produce exactly one complete report,
zero exit status, no runtime errors and continuing UI heartbeat. The report
includes `tls_drops=8` and `cpu_peer_steps=64` as well as every earlier channel
check. A deliberate failure must exit 7 without success; an unisolated page
must refuse startup. Runtime failures are not retried or ignored.

The Python oracle has 12 negative controls, including incomplete cleanup or
peer progress. Four transport controls preserve the separate bounded WebDriver
session-start budget; ordinary command/case deadlines remain unchanged. Two
browsers consume one hashed artifact, retaining capabilities, versions, transcripts,
source identity and SDK-patch evidence. Artifact retention is finite.

<span id="browser-threads-reproduce"></span>

### Reproduce

With the pinned SDK active and compiler/rust-src installed:

```sh
cargo +1.100.0 run --locked --release -p nxrs-browser-threads
python3 tests/browser-threads/run.py --self-test
python3 tests/browser-threads/prepare-std.py --self-test
BROWSER_STD_TLS_FIX=1 bash tests/browser-threads/build.sh
python3 tests/browser-threads/run.py --browser chrome \
  --site target/browser-threads/site --expected-source "$(git rev-parse HEAD)" \
  --output target/browser-threads/chrome.json
# On macOS enable Safari remote automation: sudo safaridriver --enable
python3 tests/browser-threads/run.py --browser safari \
  --site target/browser-threads/site --expected-source "$(git rev-parse HEAD)" \
  --output target/browser-threads/safari.json
```

Chrome requires the actual browser and matching ChromeDriver. `BROWSER_BINARY`
and `CHROMEWEBDRIVER` can select their installed locations. Safari uses the real
Apple driver; neither browser is substituted with a different engine.

<span id="browser-threads-architecture-and-remaining-boundaries"></span>

### Architecture and remaining boundaries

Retain ordinary main, threads and bounded channels for this candidate profile;
SDK defects should not be hidden by changing application semantics or weakening
tests. Runtime fixes need review before production use. Mobile browsers, every
std API, resource exhaustion, sustained loads, production HALs and hardware
real-time guarantees remain unqualified.

Browser HAL integration must still deliver real I/O completions to a waiting
Rust owner with bounded admission, safe ownership and working shutdown. Callbacks
must execute on a responsive browser context, not a worker trapped in a synchronous
Rust loop awaiting that callback. Keep this adaptation behind HAL/target support.
NuttX-specific results and ABI limits are in [nuttx-std.md](nuttx-std.md).

[initial]: https://github.com/yongkyuns/nxrs/actions/runs/36274987242
[tls-failure]: https://github.com/yongkyuns/nxrs/actions/runs/36287319894
[pr]: https://github.com/yongkyuns/nxrs/pull/5
[tls-source]: https://github.com/rust-lang/rust/blob/f7575a9da8e4a4fca3b5668d5a2ea7476db44b3f/library/std/src/sys/thread_local/mod.rs
[tls-key]: https://github.com/rust-lang/rust/blob/f7575a9da8e4a4fca3b5668d5a2ea7476db44b3f/library/std/src/sys/thread_local/guard/key.rs
[entry-fix]: https://github.com/rust-lang/rust/commit/f4db0a969c2a6631aefb350d7bc25ff4f900cc67

[extended]: https://github.com/yongkyuns/nxrs/actions/runs/36287691860
