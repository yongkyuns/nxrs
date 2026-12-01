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

A socket and a UART can both move bytes, but the OS gives them different
interfaces. A sensor adds a protocol and a lifetime on top of its bus. These
paths start with the Rust operation and show what it reaches on a configured
NuttX target. Profiles and board code supply the resources before the
application opens them.

<figure class="architecture-art">
  <img class="theme-light" src="../../docs/assets/nxrs-stack-paths.svg" alt="Six call paths from Rust to NuttX for networking, UART, storage, motion sensing, LED control, and threads." width="800" height="724" loading="lazy">
  <img class="theme-dark" src="../../docs/assets/nxrs-stack-paths-dark.svg" alt="Six call paths from Rust to NuttX for networking, UART, storage, motion sensing, LED control, and threads." width="800" height="724" loading="lazy">
  <figcaption>Follow each row from the Rust call to its destination. The sensor and LED paths use private device controls. The other rows call NuttX through Rust std. <a href="../../docs/assets/nxrs-stack-paths.svg">Open full-size SVG</a>.</figcaption>
</figure>

### Networking

Application → `std::net::UdpSocket::send_to` → POSIX `sendto` →
NuttX IP stack → network interface and driver.

The application sends to an IP address. NuttX routes the packet through a
configured interface. If that interface uses Wi-Fi, the Wi-Fi HAL handles
radio setup and association separately from the socket. The
[networking guide](io.md#networking) has a runnable loopback example.

### UART

GNSS acquisition worker → UBX receiver driver → `std::io::Read` on a
`File` → POSIX `read` → NuttX VFS and UART driver → receiver.

A GNSS profile selects the UART endpoint and baud rate. The GNSS HAL opens the
endpoint and uses a private `termios` binding to set the line parameters.
During acquisition, the receiver driver parses the bytes it reads through the
standard Rust interface. See [NuttX device access](../../docs/nuttx-device-access.md)
for the file and device-control paths.

### Storage

Application → `std::io::Write::write_all` on a `File` → POSIX `write` →
NuttX VFS → mounted filesystem → backing storage.

An application can write an ordinary file directly. If it needs bounded frame
records and rollback after a partial write, `storage::create_record_file`
provides that behavior above the same file APIs. See
[Files and storage](io.md#files-and-storage) for when to choose a file, a
settings store, or a recording API.

### IMU

Application → configured `imu::Device` → IMU acquisition worker →
BMI270 chip driver → `embedded_hal::i2c::I2c` → NXRS I²C resource adapter →
NuttX `I2CIOC_TRANSFER` → controller and sensor.

This example uses an I²C-connected BMI270. The profile selects the sensor and
bus. On an interrupt-driven profile, a GPIO notification wakes the HAL worker.
The chip driver drains the sensor’s FIFO through the I²C adapter, and the worker
delivers typed measurements to the application’s sink. The I²C adapter translates
bus transactions into native device controls. See
[Drivers and HALs](hardware.md) for how to choose among these interfaces.

### LED

Application → `led::Led::set` → selected LED HAL → `ioctl` with
`ULEDIOC_SETLED` → NuttX USERLED driver → board LED.

A profile that uses USERLED supplies the device endpoint. The HAL opens it as
a file and checks the LED index before issuing the control. The call is
synchronous. [Build a controller](controller.md) uses the same Rust interface
with a simulated LED so you can try it without a board.

### Threads

Application or service → `std::thread::Builder::spawn` → POSIX
`pthread_create` → NuttX scheduler → worker entry function.

NuttX schedules the worker according to its configured policy. The worker’s
Rust code can wait for a command or device event, then handle it when ready.
For an orderly stop, signal the worker and call `JoinHandle::join`, which waits
for it to finish through `pthread_join` on NuttX.
[Services and concurrency](services.md) shows the full worker lifecycle.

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

Begin with host execution and component tests. Build the same application model for a selected NuttX configuration, then test device access and resource use on the target. Existing tests cover host behavior, simulator/QEMU execution, and on-board performance and memory use.

Host execution checks portable behavior. Target compilation and ABI checks establish a different boundary; on-board measurements establish the timing and resource behavior of an actual configuration. Keep those results distinct when choosing a component.

Continue with [Choose an interface](interfaces.md) for the API map or [Services and concurrency](services.md) for a complete worker. [Why NXRS?](motivation.md) explains the design choices, and [Current status](status.md) links implementation and validation evidence.
