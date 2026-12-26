# NuttX device access from Rust

**Status:** normative device-access design for NuttX HAL providers.

A native driver exposes a resource. Rust code needs to choose how to reach
it. Reading bytes from a UART fits standard file I/O, while setting its line
discipline needs device control. The choice determines where errors, lifetime,
and any native ABI code belong. This reference applies to NuttX HAL providers.
The [hardware guide](../website/guide/hardware.md) helps application authors
choose the public interface.

The governing rule is:

> A hardware capability is implemented in its single Rust HAL crate. Use
> qualified Rust `std` APIs directly for ordinary file/socket operations. Keep
> the small amount of NuttX-specific ABI glue required for device controls
> private to the owning provider or reused resource package.

Portable applications and services see only typed capability APIs. They never
see device paths, file descriptors, `ioctl` request numbers, NuttX C structs,
or NuttX-specific error values.

This is a capability boundary, not a rule that all native code must move into
drivers. Wi-Fi/BLE adapters remain with their owning HALs. Ordinary networking
uses `std::net` without a second socket driver. Shared acquisition mechanics
live in `shared/acquisition`; reusable I²C/GPIO resource access lives in `driver/`.

The [peripheral composition design](peripheral-composition.md) and its
[migration steps](peripheral-composition-plan.md) extend this boundary to
Nxrs-owned Rust peripheral drivers over NuttX bus resources. The product profile
and explicit overlays resolve resource bindings before compilation. For composed
peripherals, a checked BSP mapping derives both NuttX Kconfig and Rust endpoint
paths from each resource selection. Products supply the binding's native pin
symbols once; declared claims use the BSP's native numbering namespace.
Port/mux encodings and electrical setup stay in NuttX board headers and drivers,
without a separate Nxrs pinctrl catalogue.
NuttX still owns registration; the build checks its effective Kconfig and
acquisition checks actual endpoints. See the composition design for supported
BSP mappings and migration from raw resource paths.

## 1. Architecture

A typical physical NuttX capability has this shape:

<figure class="architecture-art">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="assets/nxrs-device-access-dark.svg">
    <img src="assets/nxrs-device-access.svg" alt="A typed capability API leads to its private Rust NuttX provider. Qualified std file operations and minimal private device-control bindings reach NuttX native operations and the registered device driver." loading="lazy">
  </picture>
  <figcaption>The device endpoint path is shown. Qualified networking uses std::net directly; native radio SDK calls remain private to their capability. <a href="assets/nxrs-device-access.svg">Open SVG</a>.</figcaption>
</figure>

The Rust NuttX provider is the implementation. The optional C file is not
another adapter architecture. It is only an ABI boundary for operations whose
constants, structures, or calling convention are defined by target NuttX
headers.

Example with the qualified USERLED implementation:

| Boundary | USERLED implementation |
| --- | --- |
| Public Rust API | `led::open()` and `led::Led` in package `nxrs-led` |
| Private provider | `hal/led/src/platform/nuttx/mod.rs` |
| Resource acquisition | `OpenOptions` opens `/dev/userleds` |
| Typed operation | `set(index, on)` requests the private NuttX USERLED control |
| Target-header translation | `hal/led/src/platform/nuttx/ffi/userled.c` |

This is an implemented path, not a claim that every HAL or radio has a NuttX
provider. The selected `NXRS_PLATFORM` must bind a capability to an existing
implementation; an unbound capability does not acquire a mock implicitly.

## 2. NuttX device nodes are normal descriptor-backed resources

NuttX drivers commonly register character, block, or other device endpoints in
the VFS, often under `/dev`. Opening such a path yields a normal NuttX file
descriptor whose operations are dispatched through the registered driver's file
operations.

Nxrs does not need to reproduce that VFS in Rust.

When the selected NuttX Rust `std` implementation has been qualified for the
required operation, the provider should use ordinary Rust APIs directly:

- `std::fs::File` / `OpenOptions` for descriptor-backed device nodes;
- `std::io::Read` and `Write` for driver `read`/`write` operations;
- `std::net` for qualified socket operations;
- Rust ownership for the lifetime of the opened resource.

Conceptually:

| Rust operation | Native operation | NuttX dispatch |
| --- | --- | --- |
| `OpenOptions::open("/dev/imu0")` | Rust std calls NuttX `open()` | VFS resolves the registered endpoint and calls its driver `open()` |
| `File::read(...)` | Rust std calls NuttX `read()` | VFS dispatches the descriptor to the driver's `read()` |

This is the preferred path because it has no Nxrs-specific translation layer.

### Paths and device ownership

A BSP can register a logical name such as `/dev/ttyGnss`, keeping that name stable
across boards. NuttX already provides naming and driver dispatch through its
[device registrations](https://nuttx.apache.org/docs/latest/os/filesystem/special_files_dev_num.html).
The driver may reject additional opens or implement its own sharing and locking
rules; enabled [filesystem permissions](https://nuttx.apache.org/docs/latest/os/filesystem/file_permission.html)
can also restrict access.

Opening a `File` owns a descriptor, without automatically reserving a complete
GNSS protocol session. In the
[pinned NuttX UART implementation](https://github.com/apache/nuttx/blob/4268617f28ad0ed7e900a081ea1b33c9347458b3/drivers/serial/serial.c),
multiple opens share the receiver buffer. Competing readers can consume different
parts of the byte stream. Locking individual reads does not protect a command,
response and configuration sequence across calls.

NXRS adds a portable typed capability, checked configuration and an explicit
ownership lifetime around that native endpoint. One receiver owner can deliver
parsed observations to several consumers. Its Rust ownership flag applies to
callers using the configured NXRS object; direct native opens follow the native
driver's rules. See [device ownership checks and limits](static-device-composition.md#permanent-device-objects-and-temporary-sessions).

The provider still uses `File` and NuttX VFS operations. Path lookup happens at
[open](https://github.com/apache/nuttx/blob/4268617f28ad0ed7e900a081ea1b33c9347458b3/fs/vfs/fs_open.c);
later [I/O](https://github.com/apache/nuttx/blob/4268617f28ad0ed7e900a081ea1b33c9347458b3/fs/vfs/fs_read.c)
uses the descriptor's registered operations. A named static
accessor does not remove that dispatch, native buffering, synchronization or std
cost. Measure the complete selected path when making performance claims.

## 3. Typed Rust APIs, not OS APIs

The public HAL contract describes the hardware capability, not how NuttX
implements it.

Good:

~~~rust,ignore
pub trait Led {
    fn set(&mut self, index: u8, on: bool) -> Result<(), DeviceError>;
}

pub trait Imu {
    fn set_rate(&mut self, hz: u32) -> Result<(), DeviceError>;
    fn read_sample(&mut self) -> Result<Option<ImuSample>, DeviceError>;
}
~~~

Not part of a portable HAL API:

~~~rust,ignore
fn ioctl(&mut self, request: u32, argument: usize) -> ...;
fn raw_fd(&self) -> ...;
fn open_device(path: &str) -> ...;
~~~

An `ioctl` request is an implementation detail of one NuttX provider. A native
provider, browser provider, replay provider, or mock should be free to implement
the same typed Rust operation without pretending to have an `ioctl`.

## 4. How device-specific ioctl operations are implemented

Rust `std` intentionally does not provide a general device-specific `ioctl`
API. That does not justify a general-purpose Nxrs POSIX layer.

When a NuttX driver exposes a capability through `ioctl`, the corresponding
method in the private provider module translates the typed operation internally.

Preferred pattern:

~~~rust,ignore
impl Led for NuttxLed {
    fn set(&mut self, index: u8, on: bool) -> Result<(), DeviceError> {
        // Private implementation detail.
        ffi::userled_set(self.file.as_raw_fd(), index, on)
            .map_err(map_device_error)
    }
}
~~~

If the request constant and argument ABI are defined by NuttX headers, keep the
native layout on the NuttX side:

~~~c
int userled_set(int fd, uint8_t index, bool on)
{
  struct userled_s request =
    {
      .ul_led = index,
      .ul_on  = on
    };

  return ioctl(fd, ULEDIOC_SETLED,
               (unsigned long)(uintptr_t)&request);
}
~~~

The helper should be compiled with the exact selected NuttX headers.

This boundary has three purposes only:

1. obtain request values from the real NuttX header configuration;
2. construct or consume native C structures with the target ABI;
3. enter the NuttX operation that Rust `std` does not expose.

It should not implement device policy.

## 5. Keep device behavior in Rust

The dedicated Rust HAL provider owns the meaningful device implementation:

- resource acquisition and Rust lifetime;
- capability configuration and validation;
- protocol parsing and serialization;
- conversion from raw device values to typed Nxrs data;
- bounded buffers owned by the capability;
- state and lifecycle;
- provider-level error mapping;
- readiness integration required by the service execution model.

The native helper must remain mechanical. Do not move the following into C merely
because the NuttX driver is written in C:

- UBX/NMEA parsing;
- IMU sample conversion or calibration;
- retry/state machines;
- packet framing owned by the capability;
- buffering policy;
- service event generation;
- application policy.

If reusable wire-protocol logic is independent of NuttX, it belongs in the Rust
HAL or a repository-owned Rust `driver/` module rather than in the native ABI
shim.

## 6. Boilerplate rule

A NuttX provider should normally consist of:

| Path inside `hal/<capability>/src/platform/nuttx/` | Content |
| --- | --- |
| `mod.rs` | The Rust implementation |
| `ffi/` | Optional target ABI glue; omit it when unnecessary |

Do not add wrappers for operations already available through a qualified Rust
standard-library path.

In particular, do not create capability-local C wrappers merely to rename:

`open()`, `read()`, `write()`, `socket()`, `send()`, `recv()` and `close()`

when the provider can use the corresponding qualified Rust `std` facility
directly.

Legacy descriptor support and core-only POSIX wrappers now live under
`tests/nuttx/support` and `tests/nuttx/c`. Production HALs must not depend on
those fixtures or recreate a shared POSIX wrapper package. Camera-local
`close.c` exists only to return an observable close error; ordinary file
ownership and all lifecycle decisions remain in Rust.

The goal is for a new NuttX hardware capability to require mostly Rust code and,
in the common case, either no C glue or a few tiny target-header helpers.

## 7. Device paths and platform configuration

A portable service must not know that a GNSS receiver is `/dev/ttyS1`, that an
IMU is `/dev/imu0`, or which bus/address/IRQ backs either device.

Those facts belong below the portable boundary:

| Owner | Configuration responsibility |
| --- | --- |
| Product profile and NuttX board configuration | Select supported resources and native settings |
| Selected capability provider | Consume the validated, provider-local configuration |
| NuttX device node | Expose the endpoint registered by the BSP and driver |

The exact mechanism can vary by capability. Do not create one giant portable
configuration enum solely to represent provider-specific resource descriptions.

## 8. Relationship to NuttX upper/lower-half drivers

The resource exposed by NuttX may be a complete device or a raw bus/controller.
The profile and selected HAL implementation determine which is consumed.

NuttX remains responsible for low-level hardware integration such as:

- board and bus setup;
- IRQ/DMA interaction;
- lower-half driver operation;
- kernel-side synchronization and buffering;
- registration of the VFS device;
- implementation of `open/read/write/ioctl/poll` semantics.

The Nxrs Rust HAL begins at the user-facing driver contract exposed by NuttX.

For a raw bus, a Rust resource adapter implements an existing interface such as
`embedded_hal::i2c::I2c` through the NuttX descriptor. A reusable package under
`driver/<device>` owns the peripheral protocol. BMI270 and LSM6DSO directly
implement the shared synchronous IMU contract in `driver/peripheral`, retaining
chip-specific APIs. The platform catalogue owns concrete construction. The HAL owns reception timestamps,
stream sequencing, readiness, acquisition and joined cleanup. It maps device
failures into its lifecycle error vocabulary. `driver/i2c` owns the NuttX-only
bus adapter, descriptor and bounded transfers; `driver/spi` similarly implements
bounded `SpiDevice` transactions with one native sequence per transaction; NuttX still owns the controller
driver and bus serialization. The IMU's `trace/` module only adds optional
transaction timing through the embedded-hal interface. Its device owner holds
the sensor and wake resources through acquisition and joined cleanup.
`driver/gpio` owns the GPIO descriptor, registration/rollback and target ioctls;
its task-context cleanup-failure hook lets IMU retain quarantine on all failure
paths. The NuttX poll/pipe ABI used by IMU, GNSS and audio lives in
`shared/acquisition`. IMU owns readiness mode, cadence, sample admission and
teardown ordering.

The nRF53 interrupt-driven TWIM lower half uses hardware repeated-start
shortcuts for a same-address write/read or read/write pair. The caller waits
once for STOPPED, with a timeout based on wire time and the configured 50 ms
stretch and interrupt allowance. The default 128-byte per-controller DMA
buffer covers the Rust adapter's 64-byte write and 64-byte read limits
without heap allocation. Larger native requests use owned storage. A missing
STOPPED event retains that storage and blocks further transfers and final
close until the hardware actually stops. Only a completed, error-free transfer
with the expected byte counts copies read data to the caller. Unsupported
repeated-start sequences are rejected before bus I/O. The register-model test
checks these paths and late IRQ recovery. Native board linking and physical
bus timing and fault measurements remain separate qualification steps.
See the [nRF5340 TWIM specification](https://docs.nordicsemi.com/r/bundle/ps_nrf5340/page/twim.html?section=register.PUBLISH_LASTRX).

For nRF53 interrupt-driven SPI, the native controller uses an optional checked
exchange operation in the standard NuttX sequence helper. The descriptor
ioctl returns transfer faults, deselects the device and releases the bus lock.
A normal DMA chunk waits for one END interrupt; timeout or cancellation
requests STOP and requires STOPPED before reuse. Each enabled bus reserves
512 bytes for aligned TX/RX DMA storage (256 bytes each), so a failed STOP
cannot expose a released caller buffer. A later STOPPED permits recovery.
The register-model test checks the actual native driver and legacy provider
fallback. Native board linking, physical current and latency measurement
remain separate qualifications.
See the [Nordic SPIM specification](https://docs.nordicsemi.com/r/bundle/ps_nrf5340/page/spim.html-concept_svj_wt2_wr).

The native GC9A01 LCD lower half sends RGB565 words in panel byte order
using 256-byte scratch and the checked SPI operation when available. Each
rectangle holds the controller bus lock across addressing and pixel transfer.
A failed transfer returns to the caller without marking the rectangle drawn.
Initialization batches the panel clear and waits through the scheduler for
reset and sleep-out timing. The write-only LCDDEV endpoint returns ENOSYS
for unsupported reads. The native SPI model checks pixel order, bounded
transfer counts, strided input, errors and repaint. Physical panel timing
and current remain separate qualifications.
See the [GC9A01 datasheet](https://www.buydisplay.com/download/ic/GC9A01A.pdf#page=38).

For a complete NuttX device driver, the capability can consume that registered
interface directly. A resource must have one active driver owner. The CoreS3
raw-I2C profile therefore disables NuttX's BMI270 driver. Existing camera and
radio paths retain their qualified SDK/kernel ownership.

The Rust capability defines semantics and lifetime. Its NuttX provider uses
ordinary descriptor operations plus the minimum private controls required.
NuttX dispatches those operations through its upper-half `file_operations` and
lower-half driver to hardware, as shown in the [device-access figure](#1-architecture).

Nxrs therefore does not need another C "upper half" above the NuttX upper half.

## 9. Readiness and event delivery

This device-access design does not prescribe a second execution framework.

A HAL/provider may need blocking I/O, descriptor readiness, an IRQ-originated
notification, or a dedicated acquisition loop. Whatever mechanism is chosen,
the NuttX-specific wait/readiness details remain below the public capability
boundary, in its provider or the shared resource/acquisition support. They
integrate with the service communication model documented elsewhere.

Do not expose raw descriptor readiness as application policy solely because the
underlying NuttX device uses a file descriptor.

In protected builds, MCU interrupt entry and bus/DMA control remain privileged.
Nxrs user-mode acquisition waits for retained kernel notification and then
performs sensor transactions through the device interface. GPIO acknowledgement
and clearing a sensor's FIFO/status interrupt are distinct operations. Qualify
their ordering, rearming, cancellation and shutdown for the actual target.
On SMP, retain the native interrupt route and its owning CPU across
registration and teardown. See [Interrupt ownership on SMP](concurrency-event-communication.md#interrupt-ownership-on-smp).
Host tests and QEMU do not establish physical interrupt latency. The stock
CoreS3 M135 module has unwired IMU interrupts and exercises periodic FIFO wakes.

The [protected IMU ABI witness](../tests/nuttx-std/imu-protected/README.md)
cross-links the production I²C and GPIO ABI bridges in ESP32-S3 userspace and
checks their syscall entry points. Product builds require `CONFIG_BUILD_FLAT=y`.
The CoreS3 Rust qualification profile explicitly selects protected direct init
with one Rust task group. The builder verifies the two-pass configuration and
records both images. Target execution and physical timing are separate gates in
[S8](peripheral-composition-plan.md#s8--qualify-protected-execution-and-physical-deadlines).

## 10. ABI qualification

Using Rust `std` does not imply that every libc/NuttX interface is automatically
qualified on every Nxrs target.

Each production path must be qualified against the selected Rust/NuttX
configuration. In particular:

- use direct `std` functionality where that exact path has compatible target
  ABI and behavior;
- keep C-native structures behind target-header glue when the Rust binding/layout
  is not established;
- do not manually duplicate NuttX structure layouts or request-number macros in
  portable Rust;
- qualify resource lifetime, error behavior, and any required readiness path.

This is a reason to keep the native boundary small, not a reason to wrap all
ordinary I/O.

## 11. Current repository migration direction

The desired direction is already demonstrated by the NuttX standard UDP qualification,
which uses `std::net::UdpSocket` directly and contains no socket wrapper layer.

Some older camera/storage compatibility providers still route ordinary
`open/read/write/close` operations through C bridges. Those paths were useful
for earlier `no_std` and ABI qualification work, but they are not the template
for new physical HALs.

As each corresponding Rust `std` path is qualified, simplify those providers:

| Operation | Migration direction |
| --- | --- |
| Ordinary open, read, write and close | Replace the C forwarding wrapper with qualified Rust std calls into NuttX |
| Device controls requiring native ABI definitions | Retain a typed Rust method with a minimal private ioctl/ABI helper |
| Capability lifecycle and errors | Keep ownership and error policy in Rust, including existing close/error guarantees |

Existing special close/error qualification must be preserved where its stronger
lifecycle semantics are part of a capability's requirements; migration must not
silently weaken an already tested failure contract.

## 12. Design invariants

The following are architectural invariants:

- Applications and services consume typed Rust capability APIs.
- Hardware access belongs to the owning Rust HAL provider or a reusable driver
  resource adapter; consumers see the capability contract.
- NuttX device paths, descriptors and request numbers stay below that boundary.
- Qualified `std` APIs are used directly instead of being rewrapped.
- Device-specific native ABI glue is private and minimal.
- C glue contains no protocol or product logic.
- No generic Nxrs POSIX/device framework is introduced.
- Unselected capability providers and their exclusive glue are absent from the
  production dependency graph.
- New Nxrs-owned peripherals place reusable chip behavior and shared device
  contract implementations in driver packages. HALs own managed acquisition and
  resource lifetime. Existing std and embedded-hal interfaces connect resources,
  with private native glue only where the OS ABI needs it.

See [HAL capability architecture](hal-platform-architecture.md),
[architecture](architecture.md), [NuttX std qualification](nuttx-std.md), and
[NuttX descriptor ownership](nuttx-ownership.md).

NuttX camera, RTC, watchdog and flash device paths and the Wi-Fi interface name
are explicit profile values (`camera.device`, `rtc.device`, `watchdog.device`,
`flash.device`, `wifi.interface`). They select
existing BSP registrations; declaring a path does not create a driver or endpoint.
GNSS device catalogues supply UART bindings and concrete protocol constructors;
the HAL retains descriptor ownership, termios rollback and per-receiver faults.

## RTC, watchdog and raw NOR

- Use `SystemTime::now()` for OS wall time and `Instant` for elapsed time.
  [`time::open()`](../hal/time/README.md) acquires system-clock mutation controls.
  Profiles select `time = "nuttx"`. Software slew requires the repaired
  `CLOCK_TIMEKEEPING` and `CLOCK_ADJTIME` configuration.
- `rtc::open()` accesses the hardware clock directly when an application needs
  to check whether it was set or set it from a trusted source. It exchanges
  `SystemTime` values at whole-second resolution. NuttX updates its system clock
  after a successful set. Coordinate RTC writes with the system clock owner.
- Use `watchdog::arm(Duration)` with a runtime watchdog binding. The owner
  explicitly feeds the timer after verifying health and calls `disarm` to stop
  it. Closing the descriptor leaves it running. Inherited bindings use
  `watchdog::adopt()` and provide only cancellation. Existing profiles default
  to inherited mode.
- `boot::reset_cause()` reports the preceding reset on boards that implement
  NuttX's reset-cause query. It works without an update slot or a boot-control
  owner. A chip-wide reset code may have several hardware causes.
- Use `std::fs` for filesystem-backed storage. `settings::Store` persists named
  settings records on NuttX through the `/dev/config` device controls. NVS owns
  record commitment, collection and recovery. Complete payload reads check the
  stored CRC8, including when the checksum equals the erased byte. A damaged
  payload under an intact key reports `Corrupt` until explicitly repaired or
  removed. Short native transfers report an I/O error. An uncertain mutation
  makes the shared NVS mount unavailable until remount or reset rebuilds its
  write positions. Reopening a settings handle alone cannot recover that mount.
  A failed write may have committed the previous or replacement value; re-read
  after recovery before retrying. Storage-full and read-only transfer errors
  leave ordinary access available. Corruption of key metadata can make a record
  unidentifiable. The [NVS fault fixture](../tests/nuttx-std/persistence/README.md)
  qualifies the emulated failure and recovery paths.
  `flash::open()` gives an exclusive Nxrs lease on a dedicated,
  unmounted NOR partition. It uses `File` for seek, read and synchronous direct
  programming. Geometry, erase and cache invalidation use target ioctls. The
  partition must be separate from firmware slots, boot metadata, and other
  consumers. Respect the reported program and erase sizes. The flash operation
  can stall other work while the chip is busy.

The nRF53 QSPI lower half uses one 512-byte aligned DMA buffer, retained until
the matching READY interrupt. A missing event times out after 100 ms and
quarantines the buffer until a late completion. The MX25R MTD driver checks
write/erase status and failure flags, propagates native errors, and waits on
scheduler timers between busy-status reads. At 8 MHz quad I/O, transferring
256 bytes needs at least 64 µs, while MX25R6435F specifies up to 10 ms page
programming and 240 ms sector erase in low-power operation. Recording must
budget that media stall explicitly. The existing patch-series tests exercise
native register and status models, including late DMA, failed media operations
and recovery. The same nRF5340 recording lab profile and effective native
configuration linked with 137,172 bytes of flash and 7,704 bytes of static RAM,
an increase of 1,136 flash bytes and 512 bytes of reserved DMA RAM from its
previous link. All 134 ABI checks passed. Physical flash timing and larger
address modes remain separate qualification. See the [Nordic QSPI specification](https://docs.nordicsemi.com/r/bundle/ps_nrf5340/page/qspi.html)
and [MX25R6435F datasheet](https://www.macronix.com/Lists/Datasheet/Attachments/8868/MX25R6435F%2C%20Wide%20Range%2C%2064Mb%2C%20v1.6.pdf).

On the nRF5340 DK, `CONFIG_NRF5340_DK_QSPI_CONFIG_SIZE` explicitly reserves
an erase-aligned NVS prefix (at least two complete NVS blocks) and exposes only
the remaining raw partition at `/dev/mtdqspi0`. Zero keeps the stock board
layout. Partition mode never mounts or reformats the raw partition, and normal
NVS recovery is confined to its prefix. The stock MTD partition checks enforce
complete ranges before translating parent offsets. The board registers both
partitions during late initialization and rolls back the raw node if NVS
registration fails. Since native partitions have board lifetime, a failed
initialization can be retried only after reboot. See the [DK voice reference
profile](../app/voice-wearable/README.md#nrf5340-dk-reference-build).

The [peripheral fixture](../tests/nuttx-std/peripherals/README.md) uses
the WROOM and Pico 2 W BSP registrations and dedicated scratch partitions.

## Native system logging

[`hal/syslog`](../hal/syslog/README.md) sends already formatted, bounded bytes
through NuttX `syslog_write`, so Rust and native C `syslog()` diagnostics share
the selected RAMLOG channel. The Rust line retains its severity label and uses
the Rust facade's filter; it is not formatted again by C `printf`. Private
native glue obtains `CONFIG_SYSLOG_DEVPATH` from the actual target headers and
rejects configurations that could add a blocking console or another sink.

The provider opens the registered RAMLOG endpoint with Rust `File` and clamps
each read to 96 bytes. Native empty reads become `WouldBlock`, not permanent
EOF. One application reader is acquired during setup and released after its
communications owner joins. RAMLOG's reader allocation and file resources are
startup/teardown costs. The statically reserved ring overwrites old bytes;
native C calls can interleave at their buffered-write boundaries. Neither a
newline nor a telemetry chunk proves a complete, uninterrupted native record.

## GPIO, PWM and ADC resources

`driver/gpio` implements the embedded-hal pin traits over NuttX GPIO
descriptors. Digital levels use standard file reads and writes. A rising-edge
registration uses the existing cancellable task-context wait and cleanup
contract. The BSP configures the pin and edge.

`driver/pwm` implements embedded-hal duty control for a single-output timer.
`driver/adc` reads one native ADC record at a time through a nonblocking
`File`. Use the trigger operation with a software-triggered endpoint and
plain reads with a streaming endpoint. Sample values use the lower half's
units. A consumer that needs voltage supplies the device-specific conversion.
Native timer and ADC controls stay private to each driver.
