# ESP32-S3 QEMU qualification

A portable unit test can check the recorder or packet format. An emulated firmware run also exercises Cargo startup, NuttX configuration, and the connections among capture, storage, and telemetry. The recorded ESP32-S3 QEMU test runs those components through an ordinary Rust `main()` under the patched NuttX `std` runtime.

The profile selects emulated resources. Physical camera, radio, and timing claims need separate hardware evidence. For a first emulated build, start with [Building for NuttX](../website/guide/firmware.md). The [device emulation guide](../website/guide/emulation.md) compares target-instruction execution with NuttX SIM and capability-level fixtures.

<a id="current-result"></a>

## Recorded result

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

## Architecture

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

## Coverage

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

## Prepare the host tools

Use the pinned ESP32-S3 compiler and emulator on Linux x86-64 or Apple Silicon
macOS. On x64 Windows, use WSL2 with Ubuntu 24.04 and follow the Linux steps
below. An Intel Mac can use an x86-64 Linux virtual machine. These commands
build NuttX firmware in a Unix environment and need no connected board.

### Linux (including Windows WSL2)

If using Windows, install Ubuntu from PowerShell and start its WSL2 terminal.

```powershell
wsl --install -d Ubuntu-24.04
```

Keep the checkout and build files in the Linux home directory so Git
symlinks and Unix file permissions work normally. In the Ubuntu terminal,
install Rust with rustup and complete the
[Ubuntu prerequisites](../website/guide/firmware.md#prepare-ubuntu).

### Apple Silicon macOS

Install Xcode Command Line Tools (`xcode-select --install`), Rust with rustup
and the following Homebrew packages. The emulator uses Homebrew's native
shared libraries, and NuttX needs GNU make and sed.

```sh
brew install make gnu-sed gperf cmake ninja pkg-config xz python pixman libgcrypt sdl2-compat
git submodule update --init
python3 -m venv target/qemu-venv
source target/qemu-venv/bin/activate
python3 -m pip install kconfiglib==14.1.0 esptool==4.8.1
bash tools/install-qemu-tools.sh
```

The installer verifies the Apple Silicon compiler and emulator archives and
builds the ROMFS creation tool in the local bundle. Run the firmware build and
QEMU commands from the checkout in a dedicated Bash shell, after sourcing
`target/qemu-tools/environment.sh` to select the bundled compiler and GNU tools.
The pinned Xtensa Rust distribution has no Intel macOS archive.

## Reproduce on Linux x86-64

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

## Tracker device simulation

The [tracker simulator](../tests/nuttx-std/tracker-sim/README.md) uses the same
NuttX/Rust build path with local device models and accelerated guest time.
It exercises the serial, I²C, SPI, touch, settings and IP driver paths.
The full motion tracker scenario also drives the app dashboard and pairs an
independent TLS client through NuttX GATT and an emulated HCI UART controller.

## Limits

Camera bytes are synthetic and storage is tmpfs. This does not qualify a physical
ESP32-S3 camera, DMA/cache coherency, Wi-Fi/BLE radio hardware, PSRAM, persistent storage,
hardware deadlines or electrical behavior. Loopback proves the target
network/std path, not a physical radio. The private std/libc corrections remain
scoped compatibility patches rather than a claim of stock upstream NuttX std
support.
