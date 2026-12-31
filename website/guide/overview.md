# Architecture overview

NXRS provides a development environment for portable, modular Rust firmware. The central goal is to keep reusable application code independent of the operating system and board, while giving developers the familiar programming model and tools they use on a computer.

<span id="why-nxrs"></span>
<span id="why-nxrs-why-nxrs"></span>
<span id="why-nxrs-reusable-components-and-configuration"></span>
<span id="why-nxrs-keep-the-application-in-control"></span>

## Portable Rust development

Application developers write ordinary Rust programs and use Cargo to manage packages, dependencies and features. The same file, socket, thread and memory APIs used in Rust software on Linux or another host are available where the firmware target supports them. Existing Rust knowledge and many portable libraries carry over to firmware development. This reduces the need to learn a separate set of OS-specific application APIs for each target.

NXRS organizes code into a hierarchy of application logic, reusable services, hardware capability interfaces and device drivers. Applications own product policy and compose capabilities. Native operating-system calls and board configuration belong below the portable application and service interfaces.

### What portability promises

<span id="why-nxrs-what-portability-promises"></span>

The application depends on standard Rust APIs and typed capability contracts. A profile selects concrete implementations and resources for the chosen target. For example, the same LED API can control an onboard GPIO on one board or a simulated LED on a host. A capability may be absent or unavailable, in which case its API returns a typed error. Hardware availability and resource limits remain specific to each target.

<span id="why-nxrs-why-nuttx"></span>

## Why NuttX and Rust std

<span id="nuttx-and-rust-std"></span>

NXRS is developed independently. Current embedded board targets use [Apache NuttX](https://nuttx.apache.org/) as their real-time operating system (RTOS). NuttX brings Portable Operating System Interface (POSIX) APIs to microcontrollers, enabling a standard-library port to use familiar operating-system facilities. It provides scheduling, synchronization, a C library, a virtual filesystem, networking and native peripheral drivers on supported boards.

Rust `std` uses these facilities through the target's C library bindings. The Rust `libc` crate supplies the declarations for native calls and NuttX provides the implementations. Ordinary operations such as opening files, using sockets or spawning threads remain standard Rust calls. A capability HAL or resource adapter owns native operations such as setting a UART baud rate or issuing an I²C transaction. NXRS supplies the Rust target integration and validated build configuration for the selected board. Host builds use the operating system of the computer.

The [Rust std integration reference](../../docs/nuttx-std.md) describes the supported interfaces and how they reach NuttX.

<span id="design-choices-and-their-costs"></span>
<span id="why-nxrs-design-choices-and-their-costs"></span>

## Embedded hardware constraints

The hardware determines the resources available to the firmware. Firmware needs explicit budgets for flash, RAM, thread stacks, CPU time, bus bandwidth, interrupts and power. An operation that is inexpensive on a computer can become significant on a target with a small heap, limited memory bandwidth or shared peripherals. A library that compiles on the host may depend on facilities that are unavailable in an embedded profile.

Design within the target’s resource and timing limits, choose bounded storage for time-sensitive paths, and measure the deployed configuration. [Performance and memory](performance.md) explains budgeting and measurement, and [RTOS performance comparisons](design-tradeoffs.md) presents matched results.

## Components and responsibilities

<figure class="architecture-art">
  <img src="../../docs/assets/nxrs-architecture.svg" alt="Platform profiles configure reusable Rust firmware. Ordinary Rust APIs and peripheral adapters use the target operating system." width="800" height="650" loading="lazy">
  <figcaption>Profiles select device bindings and native configuration. The application and reusable services call standard Rust APIs and capability interfaces. Native providers, drivers and the operating system connect them to hardware.</figcaption>
</figure>

| Component | Responsibility | Example of a decision it owns |
| --- | --- | --- |
| Application | Construct components and define product behavior | Which workflows run, and what happens after a fault |
| Service | Provide reusable behavior with an explicit lifecycle | A recording policy or command processor |
| Capability HAL | Present a subsystem API and manage its resources | Device acquisition, delivery and cancellation |
| Device driver | Implement a device's protocol | Register access, packet parsing and physical-unit conversion |
| Resource adapter | Expose an OS resource or peripheral bus to Rust | An I²C transaction through a registered controller |
| Platform profile | Select hardware bindings and build configuration | Board, devices, buses, aliases and supported pin choices |
| Board support package (BSP) | Initialize and register native hardware resources | Controller startup and the device node it exposes |

A sensor HAL calls the device contract supplied by the catalogue and owns acquisition and the native resource lifetime. Reusable chip protocols consume bus traits. The NXRS build resolver selects the implementation from the profile and catalogue, and Cargo builds it.

Use the layers that the operation needs. Applications and services can use `std` directly for files, sockets and threads. An app can own a hardware capability directly or compose a reusable service over it. Extract a service when behavior has an independent interface, lifecycle or reuse boundary. Device drivers stay independent of application and service policy.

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
`imu` feature of `device` and a profile that supplies the primary
IMU. Add the `imu` and `messaging` dependencies. The caller provides a sink that admits typed events without waiting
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

<span id="why-nxrs-ordinary-rust-concurrency"></span>

## Concurrency

Applications start through ordinary handwritten `main()` functions. Developers choose the execution pattern that suits their workload, from synchronous control loops to independent Rust threads. NXRS provides reusable libraries that applications can select individually.

For event-driven firmware, the optional [messaging crate](../../shared/messaging/) provides bounded, typed message channels. A component can own its mutable state and use a blocking inbox to process events as they arrive. This pattern separates independent work, gives each queue a finite capacity and makes overload and shutdown behavior explicit. Synchronous operations remain useful when their timing and ownership fit the caller.

The application constructs and connects its components. Streaming HALs own device readiness, acquisition and cancellation. Components that communicate concurrently should define who owns their state, what successful admission means and how resources are retired. The [Services and concurrency](services.md) guide develops the event-driven pattern, and the [event communication reference](../../docs/concurrency-event-communication.md) describes its requirements for device and service implementations.

## Platform configuration

Cargo remains the Rust package and dependency manager. NXRS adds a target profile to select implementations, configured device instances, resources and logical names at build time. Overlays adjust a profile for another hardware variant or fixture. The native BSP and its configuration retain responsibility for board initialization and resource registration.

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

The introductory firmware derives the NuttX shell command `hello` from the selected Cargo binary. Optional `[package.metadata.nxrs.firmware]` settings override the command and entry defaults. After booting the image, type `hello` at `nsh>`; application output returns to that console. The command name, selected Rust binary, entry-task priority and entry stack are build metadata. See [Building for NuttX](firmware.md#boot-qemu) for the complete interaction.

An application's argument parsing can use `std::env::args`, and ordinary diagnostics can use `println!` or `eprintln!`. The [standard-library demo](../../app/std-demo/src/main.rs) shows a real command parser with `--list`, `--case` and an exit result. Keep the accepted command syntax, error output and exit behavior useful to both a person and a test harness.

For an application that needs its own commissioning byte stream, [the console capability](../../hal/console/src/lib.rs) exposes `console::open()` with `Read` and `Write`. Its NuttX provider owns acquisition and terminal configuration; an unbound provider reports `Unsupported`. Reading can report `WouldBlock`, so the caller needs a waiting or retry policy. This is an application I/O resource, not a shell server or a general logging subsystem.

A graphical interface, remote control protocol or companion client is application-specific. Keep its parsing and session policy with the product, then translate validated requests into typed operations. The [examples index](examples.md) links the existing application-specific work.

<span id="interfaces-and-apis-read-the-public-api-not-the-provider-layout"></span>

### Read the public API, not the provider layout

These are current entry points, not a universal HAL template. The [Rust API reference](../api.md) provides the generated library pages and symbol search. Use the package name for Cargo commands, such as `camera`. Rust library names use underscores for hyphenated package names, such as `media_recording` for `media-recording`.

| Rust library | Public contract or operation | Availability and meaning |
| --- | --- | --- |
| `messaging` | `bounded`, `Sender`, `Inbox::wait` | Default `channels` feature supplies bounded task-context messaging |
| Rust `std::net` | `UdpSocket` and `TcpStream` | Ordinary socket I/O |
| `media_recording` | `Storage` | Frame-record acceptance and flush contract; ordinary files can still use std directly |
| `media_recording` | `recording::FileRecorder::create_new` | Explicit `recording` feature; queued directory recording with bounded buffers |
| `media_recording` | `recording::record_file` | Synchronous append and rollback to an exclusively created file |
| `led` | `Led::supported`, `Led::set`, `open` | Synchronous typed controls; availability and indices depend on the selected provider |
| `console` | `open` returning a readable/writable resource | Configured commissioning console; native setup and ownership stay in its provider |

Source and detailed contracts: [messaging](../../shared/messaging/src/lib.rs), [record storage](../../service/media-recording/README.md), [LED controls](../../hal/led/src/api.rs), and [console](../../hal/console/src/platform/mod.rs).

Generate local Rust documentation for the messaging library from the NXRS checkout.

```sh
cargo doc -p messaging --no-deps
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

Start with [Getting started](getting-started.md), then build the same source for [NuttX](firmware.md). Use [Testing and debugging](testing.md) to choose the host, emulator or physical test that covers your next change.
