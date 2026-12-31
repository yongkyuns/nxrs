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

This installs `cargo-nxrs` in Cargo's bin directory (normally `~/.cargo/bin`). It uses this checkout as its SDK, so keep the checkout and rerun the installation after updating it. Run `cargo nxrs targets` from any application directory to list the available targets. For repository development, `cargo firmware` is available in the SDK checkout. The [build reference](../../docs/build-system.md#external-applications-and-package-boundaries) describes SDK selection and checkout aliases.

## Set environment variables

Some examples select an implementation for one command using an environment variable. Choose the syntax for your shell, then substitute the value and command from the guide.

| Shell | Select the mock provider and run a Cargo application |
| --- | --- |
| Bash / Zsh | `NXRS_PLATFORM=mock cargo run` |
| Other Unix shells | `env NXRS_PLATFORM=mock cargo run` |
| Windows Command Prompt | `cmd /C "set NXRS_PLATFORM=mock&& cargo run"` |
| PowerShell | `$env:NXRS_PLATFORM = 'mock'; cargo run`, then `Remove-Item Env:NXRS_PLATFORM` |

The Command Prompt command runs in a child shell. PowerShell sets the variable in the current session, so clear it after running the example before building with a different provider.

### Python and multiline commands

Host scripts require Python 3.11 or newer. Use `python3` on Linux and macOS,
`py -3` with the Windows Python launcher, or `python` in an activated Python
environment. Substitute that executable in the examples as needed.

The backslash at the end of a line in a Bash example continues the command.
For other shells, enter the same arguments on one line. Firmware setup
commands that use Bash functions, environment scripts or Ubuntu packages run
in the specified target-tool environment. On Windows, use WSL2 when a guide
requires that Linux environment.

## Create and run your application

Follow [Your first application](first-application.md) to create your own Cargo package. Then add a worker on the host or [build it for NuttX](firmware.md) and run `hello` at the `nsh>` prompt in QEMU.

## Where to look when a step fails

Keep the first failing command and its output. [Troubleshooting](testing.md#troubleshooting) walks through setup, build, and boot errors in order.

## Further examples

After the walkthrough, `std-demo` provides separate examples of collections, channels, synchronization, and deadlines:

```sh
cargo run -p std-demo -- --list
cargo run -p std-demo -- --case channels
```

See [Standard-library APIs](standard-library.md) for more recipes.
