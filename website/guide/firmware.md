# Building for NuttX

Build the `hello` package from [Your first application](first-application.md) and run it at the NuttX shell prompt. Then change the greeting, rebuild, and check that QEMU boots the new image.

The walkthrough uses Ubuntu 24.04 on x86-64 and emulates an ESP32-S3 in QEMU. It needs no physical board. If you finished the host tutorial on another computer, bring the source, manifest, and lockfile to Ubuntu. The instructions below assume `hello` is beside the NXRS checkout.

## Prepare Ubuntu

Run the Ubuntu setup commands from the NXRS checkout in Bash. The pinned ESP32-S3 compiler and emulator need the following native tools and libraries.

<!-- tutorial:packages -->
```sh
sudo apt-get update
sudo apt-get install -y build-essential git curl xz-utils unzip patch cmake ninja-build pkg-config python3 python3-venv bison flex gperf kconfig-frontends genromfs libncurses-dev zlib1g-dev libgcrypt20 libglib2.0-0 libpixman-1-0 libsdl2-2.0-0 libslirp0
```

Rust and the Cargo subcommand must already be installed as described in [Getting started](getting-started.md). Initialize the pinned native sources and a Python environment:

<!-- tutorial:prepare -->
```sh
git submodule update --init --depth 1
python3 -m venv target/tutorial-venv
source target/tutorial-venv/bin/activate
python3 -m pip install -c tools/build/nuttx/python-constraints.txt kconfiglib esptool
bash tools/install-qemu-tools.sh
```

The [Python constraints](../../tools/build/nuttx/python-constraints.txt) select the tested package versions. The installer downloads checksum-verified **development tools**: the Xtensa compiler, Rust toolchain/source bundle, and QEMU. Your application and NuttX firmware are compiled from source in the next step. The tools stay under `target/qemu-tools`; they do not replace your global Rust installation.

The build frontend discovers this local tool bundle. Do not source its `environment.sh` in your main development shell: it also selects an Xtensa-capable compiler. The QEMU command below uses a subshell so those settings cannot leak into later host builds.

## Build your source

Switch from the SDK to your application directory. Keep the Python environment active.

```sh
cd ../hello
```

<!-- tutorial:build -->
```sh
cargo nxrs build --target esp32s3_qemu_mock
```

This uses the application’s `Cargo.lock` and compiles the `hello` binary, Rust standard-library integration, and NuttX. If you skipped the host build, run `cargo generate-lockfile` first. The profile supplies the board and operating-system configuration; it does not add hardware dependencies to this standard-library-only application.

The output directory in your application is:

```text
target/build/hello-esp32s3_qemu_mock/
```

Its `nuttx/nuttx` file is the target ELF. `nuttx/nuttx.merged.bin` is the flash image QEMU will boot. Cargo and NXRS keep generated files under your application’s `target/` directory.

The directory also records the resolved profile, effective NuttX configuration, selected sources, and image checks. [Understand the build system](profiles.md#build-workflow-read-the-build-output) explains those records and how to distinguish configuration, Cargo compilation, native linking, and artifact validation.

## Boot QEMU

<!-- tutorial:qemu -->
```sh
(
  source ../nxrs/target/qemu-tools/environment.sh
  qemu-system-xtensa -nographic -machine esp32s3 -nic none -no-reboot -snapshot \
    -drive file=target/build/hello-esp32s3_qemu_mock/nuttx/nuttx.merged.bin,if=mtd,format=raw
)
```

Wait for the NuttShell (NSH) prompt inside QEMU. Enter the commands shown after `nsh>`.

```text
nsh> uname
NuttX
nsh> hello
Hello from NXRS
nsh> echo $?
0
```

`hello` is the shell command NXRS derives from the binary name. Run it again to check that the program returns to the shell. Exit QEMU with **Ctrl+A, then X**; this returns to your host Bash shell. `-snapshot` keeps emulator writes out of the built flash image. Networking is disabled for this example.

## Edit, rebuild, and run again

Change `src/main.rs` to:

<!-- tutorial:modified-source -->
```rust
fn main() {
    println!("Hello again from NXRS");
}
```

Run the host command again:

```sh
cargo run
```

Then repeat the **build** and **QEMU** commands above. At `nsh>`, `hello` must now print:

```text
Hello again from NXRS
```

Exit the previous emulator before rebuilding and boot a new process afterward. Rebuilding a file does not replace the firmware already executing in QEMU. Normal builds reuse compatible compilation output; this source edit should not need `--clean`.

## What this walkthrough establishes

The run checks that the toolchain builds the image and NuttX can start the selected application. The new greeting confirms that QEMU loaded the rebuilt image.

This profile uses test bindings and disables networking. To move to a board, choose its [profile and bindings](profiles.md#inspect-a-profile-before-changing-it), follow its boot and flashing procedure, and [test the peripherals on that board](testing.md#build-and-run-firmware).

## Add ordinary Rust concurrency

[Services and concurrency](services.md#run-the-worker-in-your-application) supplies a bounded worker for the same source project. Replace `src/main.rs` with that code, then use the same host, target-build, and QEMU commands. The shell command remains `hello`; its output becomes `Processed total: 6` after the worker has been joined.

Then [Build a controller](controller.md) uses a separate source package with the existing LED capability. Reuse the tool setup from this chapter; its explicit LED mock profile supplies the additional binding, and its NuttX command is `controller`.

## Common setup problems

| Symptom | Check |
| --- | --- |
| `no such command: nxrs` | Install `cargo-nxrs` from the SDK as described in [Getting started](getting-started.md#install-the-build-command) and check that Cargo’s bin directory is on your PATH. |
| `Linux x86_64 required` | Use an x86-64 Linux environment for the pinned target bundle. |
| Missing Kconfig tools, compiler, or shared library | Complete both dependency-installation blocks and the tool installer above. Keep the Python environment active. |
| Manifest or lockfile error | Check `Cargo.toml` and run the host Cargo command to refresh its lockfile after editing dependencies. |
| Host compilation unexpectedly uses the target compiler | Open a fresh Bash shell and activate only `target/tutorial-venv`. Use the QEMU environment in the shown subshell. |
| `hello: command not found` in NSH | Check the binary name, optional command metadata, build result and image path. |
| Old greeting after rebuilding | Stop the old QEMU process, check the build exit status, and boot the newly built image. |
| QEMU starts without an NSH prompt | Keep the boot output and consult [Troubleshooting](testing.md#troubleshooting) and the [QEMU reference](../../docs/emulation.md#nuttx-qemu). |

## Automated execution

The repository's `First firmware tutorial` workflow creates a fresh Cargo package with the guide's source. It runs the host program, builds and boots it on NuttX/QEMU, then repeats after the greeting edit and worker extension. It also creates a standalone [Blinky application](blinky.md) and runs the separate [controller tutorial](controller.md) package with the LED mock profile. Each target run checks `uname`, exact application output, the shell exit status, and a second invocation in the same boot.

[The runner](../tests/first_firmware.py) records build logs, source and image hashes, and console transcripts. It tests source builds; it does not fetch a firmware artifact. [Testing and debugging](testing.md) covers broader test suites, and [Profiles and overlays](profiles.md) covers selecting other configurations.
