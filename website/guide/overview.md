# Architecture overview

Consider an application that switches an output and saves a record. The file write can use Rust’s standard library. The output uses a capability supplied by the selected board. Knowing which path an operation takes makes it easier to move the application or decide where a change belongs.

NuttX supplies the operating system and board support. The figure shows how NXRS connects Rust to those resources and where profiles select the bindings. Use it as a map for the ownership rules below.

<figure class="architecture-art">
  <img class="theme-light" src="../../docs/assets/nxrs-architecture.svg" alt="Platform profiles configure reusable Rust firmware. Ordinary Rust APIs and peripheral access both use the NuttX foundation." loading="lazy">
  <img class="theme-dark" src="../../docs/assets/nxrs-architecture-dark.svg" alt="Platform profiles configure reusable Rust firmware. Ordinary Rust APIs and peripheral access both use the NuttX foundation." loading="lazy">
  <figcaption>The arrows show dependencies and the paths from Rust into NuttX. <a href="#follow-common-operations-through-the-system">Follow the example operations</a> to see which layers each uses. <a href="../../docs/assets/nxrs-architecture.svg">Open SVG</a>.</figcaption>
</figure>

## NuttX and Rust std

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

## Components and responsibilities

| Component | Responsibility | Example of a decision it owns |
| --- | --- | --- |
| Application | Construct components and define product behavior | Which workflows run, and what happens after a fault |
| Service | Provide reusable behavior with an explicit lifecycle | A recording policy or command processor |
| Capability HAL | Present a subsystem API and manage its resources | Device acquisition, delivery and cancellation |
| Device driver | Implement a device's protocol | Register access, packet parsing and physical-unit conversion |
| Resource adapter | Expose an OS resource or peripheral bus to Rust | An I²C transaction through a registered controller |
| Platform profile | Select hardware bindings and build configuration | Board, devices, buses, aliases and supported pin choices |
| NuttX BSP | Initialize and register native hardware resources | Controller startup and the device node it exposes |

Use the layers that the operation needs. A file write or socket exchange can use `std` directly. An application can use a capability directly when it is the natural owner. Extract a service when the behavior has a useful interface, lifecycle or reuse boundary.

A synchronous output can be a small object. Streaming acquisition may need a session with its own worker and cancellation path. [Interfaces and APIs](interfaces.md) shows both kinds of capability.

<a id="follow-one-operation-through-the-system"></a>

## Follow common operations through the system

Use ordinary Rust APIs when the operation is a socket send, a file read or
write, or a thread start. Rust `std` and NuttX take care of the native calls
and operating-system resources. Use a HAL when the operation has a
device-specific contract, like sampling motion or switching a board LED.

The paths below show what happens behind each interface. The application
chooses what to do with the data and errors. The selected profile and NuttX
supply the hardware and OS resources it can use.

<figure class="architecture-art">
  <img class="theme-light" src="../../docs/assets/nxrs-stack-paths.svg" alt="Six call paths from Rust to NuttX for networking, UART, storage, motion sensing, LED control, and threads." width="800" height="724" loading="lazy">
  <img class="theme-dark" src="../../docs/assets/nxrs-stack-paths-dark.svg" alt="Six call paths from Rust to NuttX for networking, UART, storage, motion sensing, LED control, and threads." width="800" height="724" loading="lazy">
  <figcaption>Follow each row from the Rust call to its destination. The sensor and LED paths use private device controls. The other rows call NuttX through Rust std. <a href="../../docs/assets/nxrs-stack-paths.svg">Open full-size SVG</a>.</figcaption>
</figure>

### Networking

`std::net::UdpSocket::send_to` calls POSIX `sendto`. NuttX routes the datagram through its IP stack and selected interface. Wi-Fi association belongs to its HAL. Local send completion is distinct from peer acknowledgement. See the runnable [networking example](io.md#networking).

### UART

A configured UART can be read through an ordinary `File` and Rust `Read`. NuttX VFS dispatches the read to the serial driver. For GNSS, the HAL owns UART setup and readiness, while the UBX driver parses messages. Applications use typed events. See [NuttX device access](../../docs/nuttx-device-access.md).

### Storage

Use `std::fs` and `std::io` for ordinary file operations. NuttX VFS selects the filesystem and backing storage. The caller owns record format and synchronization policy, including durability after reset. See [Files and storage](io.md#files-and-storage).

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

The [source ownership reference](../../docs/architecture.md) and [HAL architecture reference](../../docs/hal-platform-architecture.md) define the detailed boundaries. [Design an application](designing-applications.md) turns them into a practical composition exercise.

## Developing and testing

Begin with [host setup](getting-started.md), then build the same application model for [NuttX](firmware.md). Use [Testing and debugging](testing.md) to choose the host, emulator or physical test that covers your next change.
