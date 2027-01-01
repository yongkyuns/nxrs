# Getting started

<span id="getting-started-guide-index"></span>
<span id="getting-started-get-started"></span>
<span id="choose-your-starting-point"></span>

Start with a Rust program that runs on your computer. In the next tutorial, you will build the same source for NuttX and run it in QEMU without a physical board. Blinky then adds a hardware capability and concurrency.

## Choose your development environment

| Goal | Environment |
| --- | --- |
| Run the host application | Linux, macOS or Windows with Rust and Cargo |
| Build and run the ESP32-S3 firmware tutorial | Ubuntu 24.04 on x86-64 with the [target tools](firmware.md#prepare-ubuntu) |

<aside class="doc-callout" role="note">

**<span class="task-icon" aria-hidden="true">💡</span>Host versus firmware setup**

If your computer uses a different operating system or architecture, you can complete the host example there and take the application source and lockfile to the tested Ubuntu environment for the firmware walkthrough.

</aside>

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

The checkout selects the Rust and Cargo version specified in [rust-toolchain.toml](../../rust-toolchain.toml) through rustup. Run `rustup show` to check the active version. The repository’s [Cargo.lock](../../Cargo.lock) records the resolved Rust dependencies. CI and firmware builds check the lockfile with `--locked`. The next step creates your program in an unused sibling directory. Initialize the NuttX submodules later, during target setup.

<span id="first-application"></span>
<span id="first-application-your-first-application"></span>
<span id="first-application-create-a-source-project"></span>
<span id="create-and-run-your-application"></span>

## Create a source project

From the NXRS checkout, choose an unused sibling directory for the new Cargo package.

<!-- tutorial:create -->
```sh
cargo new ../hello
```

The command creates `Cargo.toml` and `src/main.rs`. Replace `../hello/src/main.rs` with this program:

<!-- tutorial:source -->
```rust
fn main() {
    println!("Hello from NXRS");
}
```

<span id="first-application-build-and-run-on-the-host"></span>

## Build and run on the host

Enter the new application directory and build it with ordinary Cargo.

```sh
cd ../hello
```

<!-- tutorial:host -->
```sh
cargo run
```

Expected application output:

```text
Hello from NXRS
```

Cargo uses your host Rust toolchain and creates `Cargo.lock` automatically. Commit the source, manifest, and lockfile in your application’s repository.

<span id="first-application-understand-the-files-you-own"></span>

## Understand the files you own

| File | What you change as the application grows |
| --- | --- |
| `src/main.rs` | Startup, component construction, error handling, and shutdown |
| Other Rust modules under `src/` | Application-specific behavior and tests |
| `Cargo.toml` | Package name, dependencies and features |
| `Cargo.lock` | The resolved dependency versions used for reproducible builds |

Your application is an independent Cargo package and can live in its own repository. The SDK workspace also supports application packages under `app/`. [Blinky](blinky.md) uses that workspace when you add local hardware capability crates with `cargo add`.

## Install the build command

The host example is complete. When you are ready to build firmware, return to the NXRS checkout (`cd ../nxrs` from the `hello` directory) in the tested target environment, and install the Cargo subcommand once:

<!-- tutorial:install -->
```sh
cargo install --path tools/build --locked
```

This installs `cargo-nxrs` in Cargo's bin directory (normally `~/.cargo/bin`). Keep the SDK checkout and rerun the installation after updating it. Run `cargo nxrs targets` to list available targets. The [build reference](../../docs/build-system.md#external-applications-and-package-boundaries) explains how the subcommand finds your SDK.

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

<span id="first-application-build-the-same-project-for-nuttx"></span>
<span id="first-application-add-firmware-metadata"></span>
<span id="first-application-add-a-device"></span>
<span id="first-application-add-a-worker"></span>
<span id="getting-started-choose-your-next-task"></span>
<span id="getting-started-understand-the-design"></span>
<span id="getting-started-develop-firmware"></span>
<span id="getting-started-test-and-evaluate"></span>
<span id="getting-started-terms-you-will-encounter"></span>
<span id="getting-started-find-a-reference"></span>
<span id="where-to-look-when-a-step-fails"></span>
<span id="further-examples"></span>

## Next steps

Continue to [Building for NuttX](firmware.md) with your `hello` package, then add hardware access in [Blinky](blinky.md). Read the [architecture overview](overview.md) for the component hierarchy or run the [worker example](worker.md#run-the-worker-in-your-application) to explore concurrency.

If a command fails, use [Testing and troubleshooting](testing.md). The [examples](examples.md) and [Rust API reference](../api.md) help when you are ready to choose a capability.
