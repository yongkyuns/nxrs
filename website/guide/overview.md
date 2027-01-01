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

Design within the target’s resource and timing limits, choose bounded storage for time-sensitive paths, and measure the deployed configuration. [Performance and memory](performance.md) explains the resource model. [Measure firmware resources](measure.md) describes the tools, and [RTOS performance comparisons](design-tradeoffs.md) presents matched results.

## Components and responsibilities

<figure class="architecture-art architecture-art--compact">
  <img src="../../docs/assets/nxrs-architecture.svg" alt="Build-time profiles select firmware. Runtime paths branch from applications to services, HALs and Rust std. Native device controls and standard APIs reach the operating system." width="500" height="654" loading="lazy">
  <figcaption>The dashed arrow shows build-time selection. Solid arrows show possible runtime calls. An application can use a HAL, Rust std or a reusable service directly. <a href="../../docs/assets/nxrs-architecture.svg">Open full-size SVG</a>.</figcaption>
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

<aside class="doc-callout" role="note">

**<span class="task-icon" aria-hidden="true">💡</span>Use the layers that the operation needs**

Applications and services can use `std` directly for files, sockets and threads. An app can own a hardware capability directly or compose a reusable service over it. Extract a service when behavior has an independent interface, lifecycle or reuse boundary. Device drivers stay independent of application and service policy.

</aside>

A synchronous output can be a small object. Streaming acquisition may need a session with its own worker and cancellation path. [Drivers and HALs](hardware.md) explains both forms.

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

The application opens a named device through its capability contract. The acquisition HAL manages the session and normalization. For a BMI270 over I²C, the driver drains the sensor FIFO using a bus trait. The NuttX adapter performs `I2CIOC_TRANSFER` through its registered controller. The application receives typed measurements and handles failure and overload.

### LED

`led::open` acquires a capability that exposes a synchronous `Led::set` operation. A NuttX USERLED provider opens the registered device and issues `ULEDIOC_SETLED`; a host fixture implements the same Rust contract with modeled output. See the [Blinky tutorial](blinky.md).

### Threads

`std::thread::Builder` starts a worker through the native pthread interface. The OS schedules it and `join()` waits for its result. Stack reservation and lifecycle belong to the code that owns the thread.

<span id="why-nxrs-ordinary-rust-concurrency"></span>

## Concurrency

Applications start through ordinary handwritten `main()` functions. Developers choose the execution pattern that suits their workload, from synchronous control loops to independent Rust threads. NXRS provides reusable libraries that applications can select individually.

For event-driven firmware, the optional [messaging crate](../../shared/messaging/) provides bounded, typed message channels. A component can own its mutable state and use a blocking inbox to process events as they arrive. This pattern separates independent work, gives each queue a finite capacity and makes overload and shutdown behavior explicit. Synchronous operations remain useful when their timing and ownership fit the caller.

The application constructs and connects its components. Streaming HALs own device readiness, acquisition and cancellation. Components that communicate concurrently should define who owns their state, what successful admission means and how resources are retired. [Services and concurrency](services.md) explains the event-driven pattern, and the [event communication reference](../../docs/concurrency-event-communication.md) describes its requirements for device and service implementations.

## Platform configuration

Cargo remains the Rust package and dependency manager. NXRS adds a target profile to select implementations, configured device instances, resources and logical names at build time. Overlays adjust a profile for another hardware variant or fixture. The native BSP and its configuration retain responsibility for board initialization and resource registration.

At runtime, an application can use `settings::Store` for persistent settings. Home-cam saves Wi-Fi settings and gateway enrollment this way; the product profile selects the backing store.

Application behavior stays in Rust; board wiring stays in the profile and platform integration. Cargo manifests remain the dependency graph. The build tools resolve configuration, prepare native inputs and invoke Cargo and NuttX; they do not generate an application's service graph. [Device composition and builds](composition.md) explains the build inputs and how they are resolved.

<span id="choose-interfaces-and-apis"></span>
<span id="the-device-shell-and-application-console"></span>
<span id="read-the-public-api-not-the-provider-layout"></span>
<span id="availability-features-and-acquisition"></span>
<span id="read-completion-and-lifecycle-semantics"></span>

<span id="interfaces-and-apis"></span>
<span id="interfaces-and-apis-availability-features-and-acquisition"></span>
<span id="interfaces-and-apis-choose-the-rust-boundary"></span>
<span id="interfaces-and-apis-development-commands"></span>
<span id="interfaces-and-apis-interfaces-and-apis"></span>
<span id="interfaces-and-apis-read-completion-and-lifecycle-semantics"></span>
<span id="interfaces-and-apis-read-the-public-api-not-the-provider-layout"></span>
<span id="interfaces-and-apis-the-device-shell-and-application-console"></span>

Applications use standard Rust for ordinary files, sockets and threads. Device-specific operations use the owning capability's typed interface. Cargo features determine whether the software is compiled, the profile supplies a binding, and the acquisition result reports runtime availability. See [Drivers and HALs](hardware.md), [Configure devices](device-configuration.md#required-and-optional-devices) and the [Rust API reference](../api.md) for the precise contracts.

The application’s shell command and entry metadata are explained in [Building for NuttX](firmware.md). [Rust APIs and I/O](standard-library.md) covers standard-library operations and the application console. [Services and concurrency](services.md) explains blocking, ownership and completion semantics.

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

The [source ownership reference](../../docs/architecture.md) and [HAL architecture reference](../../docs/hal-platform-architecture.md) define the detailed boundaries. [Build a controller](controller.md) demonstrates a composed application.

## Developing and testing

Start with [Getting started](getting-started.md), then build the same source for [NuttX](firmware.md). Use [Testing and debugging](testing.md) to choose the host, emulator or physical test that covers your next change.
