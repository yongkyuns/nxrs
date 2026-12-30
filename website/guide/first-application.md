# Your first application

Before you add a board or a device driver, get the smallest piece of your firmware working in ordinary Cargo. Create an independent Cargo package, run a greeting on your computer, and build the same program for NuttX.

Complete the [host setup](getting-started.md) and run the commands on this page from the NXRS checkout. Cargo then uses the checkout’s pinned Rust toolchain for your new package.

## Create a source project

Choose an unused sibling directory for the new package.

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

## Build and run on the host

Build and run the program using the manifest created by Cargo.

<!-- tutorial:host -->
```sh
cargo run --manifest-path ../hello/Cargo.toml
```

Expected application output:

```text
Hello from NXRS
```

From inside the application directory the equivalent command is `cargo run`. Passing the manifest path lets the checkout select the pinned Rust toolchain. It creates `Cargo.lock` automatically. Commit the source, manifest, and lockfile in your application’s repository.

## Understand the files you own

| File | What you change as the application grows |
| --- | --- |
| `src/main.rs` | Startup, component construction, error handling, and shutdown |
| Other Rust modules under `src/` | Application-specific behavior and tests |
| `Cargo.toml` | Package name, dependencies and features |
| `Cargo.lock` | The resolved dependency versions used for reproducible builds |

Keep your package in a separate directory from the NXRS checkout. You can add reusable NXRS components and other Rust libraries as ordinary Cargo dependencies.

## Build the same project for NuttX

[Building for NuttX](firmware.md) continues with `../hello/Cargo.toml`, including complete Ubuntu setup, the build command, QEMU startup, expected shell output, and an edit/rebuild cycle.

The command uses the same Cargo manifest and source:

```sh
cargo nxrs build --manifest-path ../hello/Cargo.toml --target esp32s3_qemu_mock
```

Run it after installing the tools in that chapter. `cargo nxrs` is an alias provided by the NXRS checkout. Its `--manifest-path` selects your external package, and `--target` selects the target configuration.

<span id="add-firmware-metadata"></span>

NXRS derives the NuttX command from the binary name (`hello` in this example). The default entry priority is 100 and its stack allocation is 32 KiB. [Application entry settings](../../docs/build-system.md#configuration-and-ownership) explain how to change these defaults as your application grows.

The [build reference](../../docs/build-system.md#external-applications-and-package-boundaries) covers external workspaces and SDK-root selection in more detail.

## Add a worker

If your next task is concurrency, put the worker from [Services and concurrency](services.md#run-the-worker-in-your-application) into the same `src/main.rs` and run it on your computer. When your NuttX tools are ready, build the worker with the same manifest and profile.

The [checked-in source](../examples/basic-firmware/) matches the code used in the tutorial tests.
