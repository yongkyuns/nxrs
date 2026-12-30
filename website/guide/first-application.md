# Your first application

Before you add a board or a device driver, get the smallest piece of your firmware working in ordinary Cargo. Create an independent Cargo package, run a greeting on your computer, and build the same program for an embedded target.

Complete the [host setup](getting-started.md), including the Cargo subcommand installation. Start in the NXRS checkout to create your application, then work directly in its own directory.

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

## Understand the files you own

| File | What you change as the application grows |
| --- | --- |
| `src/main.rs` | Startup, component construction, error handling, and shutdown |
| Other Rust modules under `src/` | Application-specific behavior and tests |
| `Cargo.toml` | Package name, dependencies and features |
| `Cargo.lock` | The resolved dependency versions used for reproducible builds |

This example uses a separate package so it can live in its own repository. You can also develop within the SDK workspace under `app/`, as shown in the Blinky tutorial. Add reusable NXRS components and other Rust libraries as ordinary Cargo dependencies.

## Build the same project for NuttX

[Building for NuttX](firmware.md) continues with this application, including complete Ubuntu setup, the build command, QEMU startup, expected shell output, and an edit/rebuild cycle.

The command uses the same Cargo manifest and source:

```sh
cargo nxrs build --target esp32s3_qemu_mock
```

Run it from the application directory after preparing the target tools in that chapter. NXRS discovers the current Cargo package and uses `--target` to choose its firmware configuration.

<span id="add-firmware-metadata"></span>

NXRS derives the NuttX command from the binary name (`hello` in this example). The default entry priority is 100 and its stack allocation is 32 KiB. [Application entry settings](../../docs/build-system.md#configuration-and-ownership) explain how to change these defaults as your application grows.

The [build reference](../../docs/build-system.md#external-applications-and-package-boundaries) covers external workspaces and SDK-root selection in more detail.

## Add a device

[Build a Blinky application](blinky.md) is the next step for working with a hardware capability. Create a new Cargo package, acquire a profile-selected LED and run its blink sequence on the host and in QEMU.

## Add a worker

If your next task is concurrency, put the worker from [Services and concurrency](services.md#run-the-worker-in-your-application) into the same `src/main.rs` and run it on your computer. When your NuttX tools are ready, build the worker with the same manifest and profile.

The [checked-in source](../examples/basic-firmware/) matches the code used in the tutorial tests.
