# Architecture overview

NXRS applications are ordinary Rust programs using the resources of their selected operating system. A controller may write a file through Rust `std::fs`, switch an output through a portable capability, and start independent workers through `std::thread`. The boundaries determine which code can move to a different board and which resources need target-specific setup.

This chapter explains the application, operating-system and hardware contracts, and follows representative operations from Rust to the device. Profiles select concrete bindings at build time. Runtime behavior and resource ownership remain explicit in Rust.

<figure class="architecture-art">
  <a href="../../docs/assets/nxrs-architecture.svg" aria-label="View architecture diagram at full size"><img src="../../docs/assets/nxrs-architecture.svg" alt="Platform profiles configure reusable Rust firmware. Ordinary Rust APIs and peripheral adapters use the target operating system." width="800" height="650" loading="lazy"></a>
  <figcaption>Profiles select device bindings and native configuration. Solid arrows show possible runtime calls through standard Rust APIs and device interfaces.</figcaption>
</figure>

<span id="why-nxrs-why-nxrs"></span>
<span id="why-nxrs-why-nuttx"></span>
<span id="why-nxrs-ordinary-rust-concurrency"></span>
<span id="why-nxrs-reusable-components-and-configuration"></span>
<span id="why-nxrs-keep-the-application-in-control"></span>

## Why NXRS?

NXRS keeps reusable behavior in Rust and delegates scheduling, native interfaces and hardware support to the selected platform. Profiles choose supported hardware while the application owns startup, policy and shutdown.

<span id="why-nxrs-design-choices-and-their-costs"></span>

### Design choices and their costs

| Choice | Consequence |
| --- | --- |
| Standard Rust APIs | Reuse host software where supported; check target ABI and resources |
| Cargo and profiles | Share application code across supported configurations; qualify each hardware binding |
| Explicit workers and bounded messages | Trace ownership, progress and overload; budget stacks and queue storage |
| Private native bindings | Localize ABI changes; test callback lifetime and native cleanup |

NXRS requires enough memory for the selected target configuration and workload. [Execution models and tradeoffs](design-tradeoffs.md) compares the approach with native RTOS development and cooperative Rust tasks, including measured timing and memory costs. [Current status](status.md) identifies tested environments.

<span id="why-nxrs-what-portability-promises"></span>

### What portability promises

An application depends on a typed capability contract. A selected profile supplies a supported implementation, and an absent optional device reports unavailable. Mock and simulation profiles are explicit. See [Required and optional devices](profiles.md#required-and-optional-devices).

## NuttX and Rust std

Current embedded board targets use [Apache NuttX](https://nuttx.apache.org/) as their real-time operating system. NXRS is maintained independently of the Apache NuttX project. Host targets use their native operating systems.

NuttX provides the C library, POSIX interfaces, scheduler, and board support.
Rust `std` compiled for NuttX exposes familiar Rust APIs above that foundation.
For calls that need the OS, Rust uses the `libc` crate’s declarations for the
target’s C functions, types, and constants. NuttX supplies the implementations.
For instance, NuttX implements POSIX `open` in its virtual filesystem (VFS).

Some device controls need a native binding, such as setting a UART baud rate or
issuing an I²C transaction. The owning HAL or resource adapter keeps that
binding private. Applications can use Rust’s regular file, socket, and thread
APIs directly. The [Rust std reference](../../docs/nuttx-std.md) explains how
the SDK checks compatibility with NuttX.

The kernel remains responsible for scheduling OS threads, blocking on native readiness, and providing synchronization and memory facilities. Rust ownership makes resource lifetimes explicit in the application. The implementation must still account for allocations, stack reservations, blocking locks, and error paths. Which standard-library functions are available depends on the selected NuttX configuration and qualified target ABI.

## Components and responsibilities

| Component | Responsibility | Example of a decision it owns |
| --- | --- | --- |
| Application | Construct components and define product behavior | Which workflows run, and what happens after a fault |
| Service | Provide reusable behavior with an explicit lifecycle | A recording policy or command processor |
| Capability HAL | Present a subsystem API and manage its resources | Device acquisition, delivery and cancellation |
| Device driver | Implement a device's protocol | Register access, packet parsing and physical-unit conversion |
| Resource adapter | Expose an OS resource or peripheral bus to Rust | An I²C transaction through a registered controller |
| Platform profile | Select hardware bindings and build configuration | Board, devices, buses, aliases and supported pin choices |
| Board support package (BSP) | Initialize and register native hardware resources | Controller startup and the device node it exposes |

The arrows show possible runtime calls. Applications and services use portable capability interfaces. A sensor HAL calls the device contract supplied by the catalogue and owns acquisition and the native resource lifetime. A reusable chip protocol consumes bus traits. Cargo selects the concrete implementation through the profile and catalogue.

Use the layers that the operation needs. A file write or socket exchange can use `std` directly. An application can use a capability directly when it is the natural owner. Extract a service when the behavior has a useful interface, lifecycle or reuse boundary.

A synchronous output can be a small object. Streaming acquisition may need a session with its own worker and cancellation path. [Interfaces and APIs](overview.md#interfaces-and-apis) shows both kinds of capability.

<a id="follow-one-operation-through-the-system"></a>

## Follow common operations through the system

Use ordinary Rust APIs when the operation is a socket send, a file read or
write, or a thread start. Rust `std` uses the selected operating system for
native calls and resources. Use a HAL when the operation has a
device-specific contract, like sampling motion or switching a board LED.

The paths below show what happens behind each interface. The application
chooses what to do with data and errors. The following worked paths use the current embedded runtime to show how
the selected profile and operating system supply the hardware and resources. The native calls are subject to
the selected target’s readiness, scheduling and resource limits.

<figure class="architecture-art architecture-art--detail">
  <img src="../../docs/assets/nxrs-stack-paths.svg" alt="Six call paths from Rust to NuttX for networking, UART, storage, motion sensing, LED control, and threads." width="800" height="724" loading="lazy">
  <figcaption>Follow each row from the Rust call to its destination. The sensor and LED paths use private device controls. The other rows call NuttX through Rust std. <a href="../../docs/assets/nxrs-stack-paths.svg">Open full-size SVG</a>.</figcaption>
</figure>

### Networking

`std::net::UdpSocket::send_to` calls POSIX `sendto`. NuttX routes the datagram through its IP stack and selected interface. Wi-Fi association belongs to its HAL. Local send completion is distinct from peer acknowledgement. See the runnable [networking example](standard-library.md#networking-and-storage-networking).

### UART

A configured UART can be read through an ordinary `File` and Rust `Read`. NuttX VFS dispatches the read to the serial driver. For GNSS, the HAL owns UART setup and readiness, while the UBX driver parses messages. Applications use typed events. See [NuttX device access](../../docs/nuttx-device-access.md).

### Storage

Use `std::fs` and `std::io` for ordinary file operations. NuttX VFS selects the filesystem and backing storage. The caller owns record format and synchronization policy, including durability after reset. See [Files and storage](standard-library.md#networking-and-storage-files-and-storage).

### IMU

Open a named IMU from the product composition. This example needs the
`imu` feature of `nxrs-device` and a profile that supplies the primary
IMU. Import `imu` and `messaging` from the `nxrs-imu` and `nxrs-messaging`
packages. The caller provides a sink that admits typed events without waiting
for queue capacity.

```rust
use imu::{Device, Event, Session};

fn start_imu(
    sink: impl FnMut(Event) -> messaging::DeliveryResult<Event> + Send + 'static,
) -> Result<impl Session + Send, imu::DeviceError> {
    device::imu().open_default(sink)
}
```

The returned session owns the acquisition lifetime. Your application consumes
measurements and handles errors and overload at its sink. On shutdown, request
stop and join the session so cleanup can finish before you reopen the device.

With a BMI270 on an I²C bus, the HAL worker waits for the configured trigger
and asks the chip driver to drain the FIFO. The driver uses the I²C bus trait,
and the NuttX adapter issues `I2CIOC_TRANSFER` through its private binding.
The application works with `imu::Event`; register addresses and bus details
belong below that API. The [CoreS3 example](examples.md#add-a-second-sensor-on-cores3)
shows how profiles select two devices for one application.

### LED

Use `led::open` on a profile that provides LEDs, then call the synchronous
`Led::set` method. Choose a logical LED index for the product. The handle’s
`supported()` method reports which indices are available.

```rust
use led::Led;

fn show_ready(index: u8) -> Result<(), led::DeviceError> {
    let mut output = led::open()?;
    output.set(index, true)
}
```

On a USERLED profile, the HAL opens the device as a file. It validates the
index and issues `ULEDIOC_SETLED` through a private binding. The NuttX driver
sets the board output. Keep the acquired handle in the component that owns the
indicator if it changes repeatedly. [Build a controller](controller.md) uses
the same interface with a simulated LED.

### Threads

`std::thread::Builder` starts a worker through the native pthread interface. NuttX schedules it; `join()` waits for its result. The worker owner sets its explicit stack budget and defines how work, cancellation and completion are delivered. [Services and concurrency](services.md) demonstrates a bounded worker.

## Concurrency

Applications have handwritten `main()` functions. An active component can own a thread, mutable state, and a bounded inbox. It waits for events, handles them synchronously, and supports explicit shutdown. Components that do not need independent execution remain ordinary objects or functions.

The application creates and connects owners explicitly. Streaming HALs can reuse `shared/acquisition` for worker lifetimes and readiness. Each HAL decides how samples are delivered, what happens under load and when its device can be reopened.

Queue admission, completed work and externally committed results are separate events: successful enqueueing alone does not prove a command ran or a record reached durable storage. Each interface specifies the guarantee its caller needs.

[Services and concurrency](services.md) explains this with a small command-processing example. The [event communication reference](../../docs/concurrency-event-communication.md) records delivery and lifecycle conventions.

## Platform configuration

Profiles and overlays select implementations, device instances, resources, and logical names at build time. This borrows the declarative configuration approach of device trees while retaining NuttX's BSP and native configuration.

At runtime, an application can use `settings::Store` for persistent settings. Home-cam saves Wi-Fi settings and gateway enrollment this way; the product profile selects the backing store.

Application behavior stays in Rust; board wiring stays in the profile and platform integration. Cargo manifests remain the dependency graph. The build tools resolve configuration, prepare native inputs and invoke Cargo and NuttX; they do not generate an application's service graph. [Profiles and overlays](profiles.md) explains the build inputs.

<span id="interfaces-and-apis-interfaces-and-apis"></span>
<span id="interfaces-and-apis"></span>
<span id="interfaces-and-apis-development-commands"></span>
<span id="interfaces-and-apis-choose-the-rust-boundary"></span>

## Choose interfaces and APIs

Use the ownership table above to select a Rust API. For development commands, see [Configure and build](profiles.md#build-workflow).

<span id="interfaces-and-apis-the-device-shell-and-application-console"></span>

### The device shell and application console

The introductory firmware registers `hello` as a NuttX shell command through `[package.metadata.nxrs.firmware]`. After booting the image, type `hello` at `nsh>`; application output returns to that console. The command name, selected Rust binary, entry-task priority and entry stack are build metadata. See [Building for NuttX](firmware.md#boot-qemu) for the complete interaction.

An application's argument parsing can use `std::env::args`, and ordinary diagnostics can use `println!` or `eprintln!`. The [standard-library demo](../../app/std-demo/src/main.rs) shows a real command parser with `--list`, `--case` and an exit result. Keep the accepted command syntax, error output and exit behavior useful to both a person and a test harness.

For an application that needs its own commissioning byte stream, [the console capability](../../hal/console/src/lib.rs) exposes `console::open()` with `Read` and `Write`. Its NuttX provider owns acquisition and terminal configuration; an unbound provider reports `Unsupported`. Reading can report `WouldBlock`, so the caller needs a waiting or retry policy. This is an application I/O resource, not a shell server or a general logging subsystem.

A graphical interface, remote control protocol or companion client is application-specific. Keep its parsing and session policy with the product, then translate validated requests into typed operations. The [examples index](examples.md) links the existing application-specific work.

<span id="interfaces-and-apis-read-the-public-api-not-the-provider-layout"></span>

### Read the public API, not the provider layout

These are current entry points, not a universal HAL template. The [Rust API reference](../api.md) provides the generated library pages and symbol search. Its catalog distinguishes the Cargo package name used with `-p` from the Rust library name: for example, package `nxrs-camera` declares library `camera`.

| Package / Rust library | Public contract or operation | Availability and meaning |
| --- | --- | --- |
| `nxrs-messaging` / `messaging` | `bounded`, `Sender`, `Inbox::wait` | Default `channels` feature supplies a task-context wrapper around standard bounded channels |
| Rust `std::net` | `UdpSocket` and `TcpStream` | Ordinary socket I/O |
| `nxrs-media-recording` / `media_recording` | `Storage` | Frame-record acceptance and flush contract; ordinary files can still use std directly |
| `nxrs-media-recording` / `media_recording` | `recording::FileRecorder::create_new` | Explicit `recording` feature; queued directory recording with bounded buffers |
| `nxrs-media-recording` / `media_recording` | `recording::record_file` | Synchronous append and rollback to an exclusively created file |
| `nxrs-led` / `led` | `Led::supported`, `Led::set`, `open` | Synchronous typed controls; availability and indices depend on the selected provider |
| `nxrs-console` / `console` | `open` returning a readable/writable resource | Configured commissioning console; native setup and ownership stay in its provider |

Source and detailed contracts: [messaging](../../shared/messaging/src/lib.rs), [record storage](../../service/media-recording/README.md), [LED controls](../../hal/led/src/api.rs), and [console](../../hal/console/src/platform/mod.rs).

Generate local Rust documentation for the messaging library from the NXRS checkout.

```sh
cargo doc -p nxrs-messaging --no-deps
```

Cargo reports the output location. The [published API catalog](../api.md#coverage-and-features) lists the additional features used for each documented package. Follow the component’s build instructions when you need docs for a target-specific provider.

<span id="interfaces-and-apis-availability-features-and-acquisition"></span>

### Availability, features and acquisition

Check these in order when a capability is unavailable.

1. **Is the software compiled?** Cargo dependencies and features select available code.
2. **Does this configuration bind the hardware capability?** The profile selects supported implementations and resources.
3. **Can it be acquired now?** The constructor or acquisition call reports actual resource availability and initialization errors.

`camera::replay` and `media_recording::recording` are optional software features. Enable them on their respective Cargo dependencies to use real files, including in a test with a mock device binding. TCP and UDP use `std::net` on a target with the required networking support.

For a capability that must exist, an application can declare `required-capabilities` in its manifest so the build rejects a missing binding. Optional capabilities are handled at acquisition. A mock binding can satisfy configuration checks in a test profile; that check is separate from physical device operation. See [Required and optional devices](profiles.md#required-and-optional-devices).

<span id="interfaces-and-apis-read-completion-and-lifecycle-semantics"></span>

### Read completion and lifecycle semantics

Before calling an unfamiliar API, answer these questions from its contract:

| Question | What to look for |
| --- | --- |
| Can this call wait? | A blocking operation, nonblocking admission result, timeout or pending state |
| Who owns the input after success or failure? | A borrow, moved value, copied payload or returned rejected value |
| What does success prove? | Admission, completed I/O, committed records or an application acknowledgement |
| How is overload reported? | `Full`, `Busy`, a gap counter, replacement semantics or an explicit rejection |
| What happens after a fault? | Retryable error, terminal retained failure or an unavailable resource |
| How does it stop? | Cancellation, wakeup, draining, joining and the precise meaning of `Drop` |

Check the meaning of errors in the specific API. A recorder’s `Busy` may call for retrying a flush. In an acquisition API, it may mean another caller owns the resource.

Continue with [Designing an application](services.md#designing-an-application) to choose the boundaries, then [Build a controller](controller.md) to run a complete command, output and shutdown path. The controller's completion tickets demonstrate the distinction between admission and a handled result using the existing LED contract.

## Find the code you need

| Your task | Start here | Keep out of it |
| --- | --- | --- |
| Change a product workflow | `app/<application>/` or your external Cargo package | Board identities and native device paths |
| Reuse a behavior across applications | `service/<behavior>/` | Concrete chip selection |
| Add a subsystem operation | `hal/<capability>/` | Unrelated product policy |
| Implement a chip protocol | `driver/<device>/` | Service threads and application dependencies |
| Change board wiring or add a product variant | `platform/` and the owning NuttX BSP | Runtime workflow decisions |
| Change profile resolution or build preparation | `tools/` | Firmware runtime behavior |
| Share a layer-independent contract | `shared/` | A new mandatory runtime or global registry |

The [source ownership reference](../../docs/architecture.md) and [HAL architecture reference](../../docs/hal-platform-architecture.md) define the detailed boundaries. [Design an application](services.md#designing-an-application) turns them into a practical composition exercise.

## Developing and testing

Begin with [host setup](getting-started.md), then build the same application model for [NuttX](firmware.md). Use [Testing and debugging](testing.md) to choose the host, emulator or physical test that covers your next change.
