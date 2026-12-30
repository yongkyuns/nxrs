# Getting started

Set up your computer to run a small Rust program with Cargo. You’ll need Git, Rust, and a native linker. The host steps work on Linux, macOS, and Windows. The optional NuttX walkthrough uses Ubuntu 24.04 on x86-64 to build and boot the same program in QEMU.

## Choose your starting point

If you’re new to NXRS, install the host tools below and continue to your first application. If your application already runs on the host, go to [Building for NuttX](firmware.md). For an existing firmware project, use the [task index](start-here.md#choose-your-next-task) to find configuration, testing, and example guides.

## Install the host tools

Install [Git](https://git-scm.com/install/) and [Rust through rustup](https://rustup.rs/). Install the native build tools for your host:

- **Linux:** a C compiler and linker, such as Ubuntu’s `build-essential` package.
- **macOS:** Xcode Command Line Tools (`xcode-select --install`).
- **Windows:** Visual Studio C++ Build Tools with the Rust MSVC toolchain.

The first host program needs only these tools and has no Cargo library dependencies. For firmware builds, [Prepare Ubuntu](firmware.md#prepare-ubuntu) installs the pinned native sources, ESP32-S3 toolchain and Python packages. Repository Python checks require Python 3.11 or newer. The Ubuntu tutorial uses Python 3.12.

## Get the NXRS source

<!-- tutorial:quick-start -->
```sh
git clone --depth 1 https://github.com/yongkyuns/nxrs.git
cd nxrs
cargo run --locked --manifest-path website/examples/basic-firmware/Cargo.toml --bin hello
```

The program prints `Hello from NXRS`. The shallow clone keeps the first download small. Omit `--depth 1` if you need the full repository history.

The checkout selects the Rust and Cargo version specified in [rust-toolchain.toml](../../rust-toolchain.toml) through rustup. Run `rustup show` to check the active version. The repository’s [Cargo.lock](../../Cargo.lock) pins the resolved Rust library dependencies for `--locked` builds. Keep the terminal in the NXRS root so Cargo uses the pinned toolchain. The next guide creates your program in an unused sibling directory, `../my-firmware`. Initialize the NuttX submodules later, during target setup.

## Create and run your application

Follow [Your first application](first-application.md) to create your own Cargo package. Then add a worker on the host or [build it for NuttX](firmware.md) and run `hello` at the `nsh>` prompt in QEMU.

## Where to look when a step fails

Keep the first failing command and its output. [Troubleshooting](testing.md#troubleshooting) walks through setup, build, and boot errors in order.

## Further examples

After the walkthrough, `std-demo` provides separate examples of collections, channels, synchronization, and deadlines:

```sh
cargo run --locked -p nxrs-std-demo -- --list
cargo run --locked -p nxrs-std-demo -- --case channels
```

See [Standard-library APIs](standard-library.md) for more recipes.
