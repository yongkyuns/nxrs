# Your first application

Before you add a board or a device driver, get the smallest piece of your firmware working in ordinary Cargo. Here you’ll create an independent package, run a greeting on your computer, and add the metadata NuttX uses to expose the program as a shell command.

Complete the [host setup](getting-started.md) and run the commands on this page from the NXRS checkout. Cargo then uses the checkout’s pinned Rust toolchain for your new package.

## Create a source project

Choose an unused sibling directory for the new package.

<!-- tutorial:create -->
```sh
cargo new --bin --edition 2024 --name nxrs-basic-firmware --vcs none ../my-firmware
```

The command creates `Cargo.toml` and `src/main.rs`. Replace `../my-firmware/src/main.rs` with this program:

<!-- tutorial:source -->
```rust
fn main() {
    println!("Hello from NXRS");
}
```

## Add firmware metadata

Replace `../my-firmware/Cargo.toml` with the following complete manifest:

<!-- tutorial:manifest -->
```toml
[package]
name = "nxrs-basic-firmware"
version = "0.1.0"
edition = "2024"

[workspace]

[[bin]]
name = "hello"
path = "src/main.rs"

[package.metadata.nxrs.firmware]
bin = "hello"
command = "hello"
priority = 100
stack-size = 65536
```

`[package]`, `[workspace]`, and `[[bin]]` are Cargo settings. The package owns its workspace and lockfile. `hello` is the binary name; no NXRS runtime dependency is needed for this program.

The firmware builder reads the metadata below. The 64 KiB stack is the allocation for this tutorial’s entry task. Measure the stack your program needs separately.

| Manifest value | Meaning in this example |
| --- | --- |
| Package `nxrs-basic-firmware` | Cargo's package identity |
| Binary `hello` | The executable target selected by Cargo and the frontend |
| Firmware `command = "hello"` | The command you will type at the NuttX shell |
| Firmware `priority = 100` | The requested priority of the application entry task |
| Firmware `stack-size = 65536` | The entry task's requested stack allocation in bytes |

Keep firmware metadata with the application because it describes how that entry point runs. Board names, device addresses, and native pin settings belong in [profiles](profiles.md). Additional threads choose their own stack requirements; changing the entry stack does not set every worker's stack.

## Build and run on the host

Generate the lockfile from the manifest you just wrote, then build and run:

<!-- tutorial:lock -->
```sh
cargo generate-lockfile --offline --manifest-path ../my-firmware/Cargo.toml
```

<!-- tutorial:host -->
```sh
cargo run --locked --manifest-path ../my-firmware/Cargo.toml --bin hello
```

Expected application output:

```text
Hello from NXRS
```

Cargo builds and runs the host executable with the checkout’s Rust toolchain. Keep the source, manifest, and lockfile together in your application’s repository.

## Understand the files you own

| File | What you change as the application grows |
| --- | --- |
| `src/main.rs` | Startup, component construction, error handling, and shutdown |
| Other Rust modules under `src/` | Application-specific behavior and tests |
| `Cargo.toml` | Dependencies, supported features, binary targets, and entry metadata |
| `Cargo.lock` | The resolved dependency versions used for reproducible builds |

The `[workspace]` table gives this package its own workspace and lockfile. Keep it in a separate directory from the NXRS checkout. Later, you can declare reusable NXRS components and other Rust libraries as ordinary Cargo dependencies.

## Build the same project for NuttX

[Building for NuttX](firmware.md) continues with `../my-firmware/Cargo.toml`, including complete Ubuntu setup, the build command, QEMU startup, expected shell output, and an edit/rebuild cycle.

The command will be:

```sh
cargo nxrs build --manifest-path ../my-firmware/Cargo.toml --target esp32s3_qemu_mock
```

Run it after installing the tools in that chapter. `cargo nxrs` is an alias provided by the NXRS checkout. Its `--manifest-path` selects your external source package, and `--target` selects the target configuration. The build compiles the application, its Rust standard library, and NuttX into one target image.

The [build reference](../../docs/build-system.md#external-applications-and-package-boundaries) covers external workspaces and SDK-root selection in more detail.

## Add a worker

If your next task is concurrency, put the worker from [Services and concurrency](services.md#run-the-worker-in-your-application) into the same `src/main.rs` and run it on your computer. When your NuttX tools are ready, build the worker with the same manifest and profile.

The [checked-in source](../examples/basic-firmware/) matches the code used in the tutorial tests.
