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
[qualification checklist](peripheral-composition.md#composition-qualification) extend this boundary to
Nxrs-owned Rust peripheral drivers over NuttX bus resources. The product profile
and explicit overlays resolve resource bindings before compilation. For composed
peripherals, a checked BSP mapping derives both NuttX Kconfig and Rust endpoint
paths from each resource selection. Products supply the binding's native pin
symbols once; declared claims use the BSP's native numbering namespace.
Port/mux encodings and electrical setup stay in NuttX board headers and drivers,
without a separate Nxrs pinctrl catalogue.
NuttX still owns registration; the build checks its effective Kconfig and
acquisition checks actual endpoints. See the composition design for supported
BSP mappings.

## 1. Architecture

A typical physical NuttX capability has this shape:

<figure class="architecture-art">
  <img src="assets/nxrs-device-access.svg" alt="A typed capability API leads to its private Rust NuttX provider. Qualified std file operations and minimal private device-control bindings reach NuttX native operations and the registered device driver." loading="lazy">
  <figcaption>The device endpoint path is shown. Qualified networking uses std::net directly; native radio SDK calls remain private to their capability. <a href="assets/nxrs-device-access.svg">Open SVG</a>.</figcaption>
</figure>

The Rust NuttX provider is the implementation. The optional C file is not
another adapter architecture. It is only an ABI boundary for operations whose
constants, structures, or calling convention are defined by target NuttX
headers.

Example with the qualified USERLED implementation:

| Boundary | USERLED implementation |
| --- | --- |
| Public Rust API | `led::open()` and `led::Led` in package `led` |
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
driver's rules. See [device ownership checks and limits](peripheral-composition.md#static-device-composition-permanent-device-objects-and-temporary-sessions).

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

Rust owns acquisition, configuration and validation, protocol parsing, bounded buffers, error
mapping, retries, cancellation and cleanup. Put reusable chip/protocol code in `driver/`; keep
ABI translation with the consuming provider. See [HAL implementation
boundaries](hal-platform-architecture.md#required-implementation-boundaries).

## 6. Boilerplate rule

A provider normally consists of a Rust module and optional private `ffi/`. Use qualified std
file, network and thread APIs directly. Legacy core-only POSIX wrappers under `tests/nuttx/` are
fixture support. Keep native helpers limited to the operation and ABI std cannot express.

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

NuttX owns BSP initialization, interrupts, DMA, kernel synchronization, VFS registration and
device operations. A complete registered driver may be consumed directly. For a raw bus, a Rust
resource adapter implements its transaction interface, and a reusable Rust chip driver
implements the protocol. The HAL owns managed acquisition and lifetime. For example, the CoreS3
raw I²C configuration uses the Rust BMI270 driver and leaves the competing native sensor driver
disabled.

Qualify the complete bus transaction, buffer ownership and recovery. Nordic TWIM uses hardware
repeated starts and a bounded STOPPED wait; SPIM uses checked transfers and retains DMA storage
after a failed stop. The GC9A01 display’s checked SPI path preserves rectangle atomicity and
reports transfer failures for repaint. See the [native patch inventory](upstream-patchsets.md)
and [peripheral tests](../tests/nuttx-std/peripherals/README.md) for the exact driver changes
and qualified cases.

[Original detailed reference](https://github.com/yongkyuns/nxrs/blob/6b34010a7b47cf36c29c7fc016ed3c23c1396f87/docs/nuttx-device-access.md#8-relationship-to-nuttx-upperlower-half-drivers).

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
[S8](peripheral-composition.md#composition-qualification-s8--qualify-protected-execution-and-physical-deadlines).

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

<span id="11-current-repository-migration-direction"></span>

## 11. Extending a provider

Use the current [HAL rules](hal-platform-architecture.md) and [static composition](peripheral-composition.md#static-device-composition) for new work. Ordinary file and socket operations use Rust std. Capability-specific native controls remain with their HAL or resource adapter. Preserve the existing lifecycle, ABI and platform-selection checks.

## 12. Design invariants

The [HAL architecture](hal-platform-architecture.md) governs capability ownership, dependency
direction, provider isolation and minimal native glue. NuttX paths are selected by profile/BSP
wiring and never appear in portable app/service policy. A declared endpoint must actually be
registered. See [static device
identity](peripheral-composition.md#static-device-composition-resource-identity-sharing-and-enforcement) and [NuttX
descriptor ownership](nuttx-device-access.md#descriptor-ownership).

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
  `flash::Partition` is the shared contract for raw, unmounted NOR partitions.
  `flash::open()` acquires the configured data partition, using `File` for seek,
  read and synchronous direct programming. Geometry, erase and cache invalidation
  use target ioctls. The data partition must be separate from firmware slots,
  boot metadata and other consumers. The MCUboot provider obtains the slot path
  and capacity from the native boot map, then opens that partition through the
  same flash HAL and `File` provider. The boot HAL reserves the trailer using
  the native metadata alignment and admits the trial. Signed boot profiles bind
  `flash` without requiring a data `flash.device` when only the boot slots are used.
  Respect the reported program and erase sizes. A flash operation can stall
  other work while the chip is busy.

The Nordic QSPI driver holds DMA storage until matching completion, reports timeout and
quarantines uncertain transfers. NOR programming and erasing may stall the owner; size recording
buffers from the actual media bounds. `CONFIG_NRF5340_DK_QSPI_CONFIG_SIZE` reserves an
erase-aligned NVS prefix and exposes the remaining raw partition. It must remain unmounted and
separate from settings. See the [voice reference
profile](../app/voice-wearable/README.md#nrf5340-dk-reference-build), [peripheral
fixture](../tests/nuttx-std/peripherals/README.md) and [original measured
configuration](https://github.com/yongkyuns/nxrs/blob/6b34010a7b47cf36c29c7fc016ed3c23c1396f87/docs/nuttx-device-access.md#rtc-watchdog-and-raw-nor).

## Native system logging

Use the [native system log contract](../hal/syslog/README.md) for RAM-only routing and bounded
nonblocking retrieval. The logging facade and native callers use the same syslog sink. Acquire
one reader at startup, keep it through communications work and release after join. Ring
overwrite and framing loss remain explicit; a chunk may split a line.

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

<span id="descriptor-ownership-nuttx-descriptor-ownership-and-failed-close"></span>
<span id="descriptor-ownership"></span>

## Descriptor ownership and failed close


**Can a failed close be retried safely?** At the inspected NuttX boundary, the descriptor number has already been consumed when the lower driver reports an error. Retrying that number can close an unrelated resource that reused it. Consume Rust ownership once, retain the error, and handle uncertain device cleanup separately.

This note explains the specific native lifetime rule and its regression witness. It is not a general close rule for every OS. See [NuttX device access](nuttx-device-access.md) for current provider design.

<span id="descriptor-ownership-the-reviewed-bug"></span>

### The reviewed bug

The initial Rust OwnedFd retained its descriptor number when close returned
an error. That assumed the number still referred to the original resource.
At the pinned NuttX revision this is false: fdlist_close uninstalls the fd
before file_put reports a driver close error. Retrying the number, including
from Drop, can close a different application's newly opened resource.

Source inspected: NuttX `89434949d51104c8363111d23dcdaf22e7d499ab`,
`fs/inode/fs_files.c` (fdlist_close/file_put) and `fs/vfs/fs_close.c`.
This conclusion is tied to that implementation, not a universal claim about
all POSIX systems or every future NuttX version.

<span id="descriptor-ownership-repaired-semantics"></span>

### Repaired semantics

The legacy `OwnedFd` and read-device `DeviceCamera` now live under
`tests/nuttx/support`, alongside their core-only qualification. Production video
capture owns its `File` in Rust and uses camera-local `close.c` only to return
the status of an explicitly consumed close. The legacy fixture's measured
results are not qualification of a newly changed platform implementation.

OwnedFd consumes its number before calling the C bridge, whether the call
succeeds or fails. It stores any close error. Repeated close requests return
that error without another syscall; access to a consumed descriptor also
fails before entering C. Drop never retries a consumed number.

A DeviceCamera close failure therefore remains terminal and visible. The
owner cannot restart the same failed instance, and a service waiting for
successful shutdown must not reinterpret repeated failure as completion.
This does not prove that a failing physical driver cleaned up its resources;
a supervisor must escalate terminal cleanup failure rather than loop forever.
The portable Camera stop contract permits retryable failures, but a retry
cannot resurrect a consumed OS descriptor. Kernel/driver lifetime and Rust
handle lifetime must be treated separately.

<span id="descriptor-ownership-shared-sim-and-qemu-regression"></span>

### Shared sim and QEMU regression

A small test-only probe is registered as a genuine NuttX read device. Its
normal close succeeds, releasing its inode and descriptor. The test build
interposes only the bridge's close symbol, calls the real bridge/target close,
opens /dev/null to reuse the exact released number, then returns a synthetic
I/O error. The number must actually be reused; the test cannot pass vacuously.
This models the real consumed-descriptor/error case without creating a
lower-half close failure that leaks an inode in the pinned kernel.

The Rust test then checks that reads fail without modifying the destination,
restart is rejected, four stop retries preserve the error, and Drop leaves
the sentinel open. Only one bridge close invocation is permitted. Finally,
the C verifier deliberately closes the sentinel and requires EBADF as a
negative control. The probe is unregistered, so the second same-kernel
invocation exercises fresh registration and cleanup.

The Python transcript oracle requires exactly one RC_TARGET_CLOSE result per
invocation in both sim and QEMU. Self-tests reject missing/duplicate results,
unobserved descriptor reuse, multiple close attempts, lost sentinel ownership,
and a broken negative control. Existing sensor open/close counters and frame
expectations are unchanged because the probe is a separate device.

All fault controls live in tests/nuttx/c and tests/nuttx's qualification
module, not the portable HAL/services. The production bridge source still
calls normal NuttX close; test-build symbol interposition is explicit in the
fixture Makefile. This is descriptor-lifetime qualification, not physical
driver teardown, persistent-storage failure or power-loss qualification.
