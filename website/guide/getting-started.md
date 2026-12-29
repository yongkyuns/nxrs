# Getting started

Set up your computer to run a small Rust program with Cargo. You’ll need Git, Rust, and a native linker. The host steps work on Linux, macOS, and Windows. The optional NuttX walkthrough uses Ubuntu 24.04 on x86-64 to build and boot the same program in QEMU.

## Choose your starting point

If you’re new to NXRS, install the host tools below and continue to your first application. If your application already runs on the host, go to [Building for NuttX](firmware.md). For an existing firmware project, use the [task index](start-here.md#choose-your-next-task) to find configuration, testing, and example guides.

## Install the host tools

Install [Git](https://git-scm.com/install/) and [Rust through rustup](https://rustup.rs/). Install the native build tools for your host:

- **Linux:** a C compiler and linker, such as Ubuntu’s `build-essential` package.
- **macOS:** Xcode Command Line Tools (`xcode-select --install`).
- **Windows:** Visual Studio C++ Build Tools with the Rust MSVC toolchain.

The first host program only needs the tools above. Install Python and the ESP32-S3 tools when you reach [Prepare Ubuntu](firmware.md#prepare-ubuntu).

## Get the NXRS source

```sh
git clone https://github.com/yongkyuns/nxrs.git
cd nxrs
rustup show
```

`rustup show` lists the active toolchain. Check that it matches `rust-toolchain.toml` in the checkout. Keep the terminal in the NXRS root so Cargo uses that toolchain. The next guide creates your program in an unused sibling directory, `../my-firmware`. Initialize the NuttX submodules later, during target setup.

## Create and run your application

Follow [Your first application](first-application.md) until your terminal prints `Hello from NXRS`. Then add a worker on the host or [build it for NuttX](firmware.md) and run `hello` at the `nsh>` prompt in QEMU.

## Where to look when a step fails

Keep the first failing command and its output. [Troubleshooting](testing.md#troubleshooting) walks through setup, build, and boot errors in order.

## Further examples

After the walkthrough, `std-demo` provides separate examples of collections, channels, synchronization, and deadlines:

```sh
cargo run --locked -p nxrs-std-demo -- --list
cargo run --locked -p nxrs-std-demo -- --case channels
```

See [Standard-library APIs](standard-library.md) for more recipes.
