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

```sh
git clone --depth 1 https://github.com/yongkyuns/nxrs.git
cd nxrs
```

The shallow clone keeps the first download small. Omit `--depth 1` if you need the full repository history.

The checkout selects the Rust and Cargo version specified in [rust-toolchain.toml](../../rust-toolchain.toml) through rustup. Run `rustup show` to check the active version. The repository’s [Cargo.lock](../../Cargo.lock) records the resolved Rust dependencies. CI and firmware builds check the lockfile with `--locked`. The next guide creates your program in an unused sibling directory, `../hello`. Initialize the NuttX submodules later, during target setup.

## Install the build command

From the NXRS checkout, install the Cargo subcommand once:

<!-- tutorial:install -->
```sh
cargo install --path tools/build --locked
```

This installs `cargo-nxrs` in Cargo's bin directory (normally `~/.cargo/bin`). It uses this checkout as its SDK, so keep the checkout and rerun the installation after updating it. Run `cargo nxrs targets` from any application directory to list the available targets. In the SDK checkout, `cargo firmware` is also available through a Cargo alias. The existing `cargo nxrs` checkout alias still works for repository development. Cargo may warn about the alias when the installed command is also on your PATH.

## Create and run your application

Follow [Your first application](first-application.md) to create your own Cargo package. Then add a worker on the host or [build it for NuttX](firmware.md) and run `hello` at the `nsh>` prompt in QEMU.

## Where to look when a step fails

Keep the first failing command and its output. [Troubleshooting](testing.md#troubleshooting) walks through setup, build, and boot errors in order.

## Further examples

After the walkthrough, `std-demo` provides separate examples of collections, channels, synchronization, and deadlines:

```sh
cargo run -p nxrs-std-demo -- --list
cargo run -p nxrs-std-demo -- --case channels
```

See [Standard-library APIs](standard-library.md) for more recipes.
