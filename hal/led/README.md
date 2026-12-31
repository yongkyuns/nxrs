# LED capability

`led::open()` acquires the profile-selected LED set through a portable synchronous
API. One owner controls the configured endpoint until it drops; a competing open
returns `Busy`, including from another task. Unbound builds return `Unsupported`.
The crate owns `Device`, `Led`, `LedSet`, and `DeviceError`; callers use the same
API for NuttX and mock providers:

```rust,ignore
use led::Led;
let mut leds = led::open()?;
leds.set(0, true)?;
leds.set(0, false)?;
```

Catalogues expose `device::led::primary_led()`, `device::led::led()` and
configured aliases. Each returns the same permanent `Device`, whose `id()` is
`"led"`. Import `led::Device` to call its `open()` method. One profile selects one
LED set; aliases name that whole set, and do not create another owner or endpoint.

The mask denotes supported logical indices, not current output state. Invalid
indices (32 or greater) produce `InvalidData`; absent indices produce
`Unsupported` without calling the driver. The provider caches the supported mask
at acquisition.

The permanent device owns the atomic guard used by named access, `led::open()`
and `UserLeds::open()`. Acquisition happens before opening or querying the native
device. Failed setup releases it; normal Drop closes the `File`
first. Native code opening the device directly is outside this contract. The guard
adds no worker, queue or heap allocation. Timing depends on the native driver.
Its lease stores no pointer or ID. Catalogue construction exposes a reference to
this one instance, with no public constructor for duplicate physical objects.

Explicit `MockLeds::new()` values remain independent test fixtures, separate from
the global `open()` API. On a core-only target without atomic compare/exchange,
global mock acquisition returns `Unsupported`; independent fixtures still work.

## Target integration gate

The `nuttx` provider compiles only for a NuttX target. The host
unit-test exception supplies two fake controls; it is not a native provider.

The product profile owns target integration:

1. Configure/register the board's NuttX USERLED device and select the provider in
   that product platform, not in application/service manifests.
2. Build through the NuttX frontend, which supplies the configured target
   compiler and headers to the LED package's build script. That package owns
   `userled.c` and its archive; firmware Makefiles need no copied HAL sources.
3. The default provider binding is `/dev/userleds`. A target profile may set
   `[led].device` to a different `/dev/` path. The build script validates it and
   emits `NXRS_USERLED_PATH`; the `esp32s3-userled` qualification profile selects
   `/dev/nxrs-userled`.
4. Qualify File open/drop, native control signatures, positive-errno translation,
   supported masks (including holes/high bit), on/off, failed query cleanup, and
   repeated lifecycle against the pinned target. Confirm the required driver is
   registered; `/dev/led0` and `/dev/userleds` are not interchangeable aliases.

`File` opens an existing device write-only, without create/truncate. Only one Rust
owner exists; a failed capability query drops the same File. The two C helpers
return 0 or captured positive errno and never retain an fd/pointer. Native request
constants and `userled_s` layout stay entirely in C. A compile-time width check
rejects drift in the native mask type instead of truncating silently.

The chosen lifetime contract uses standard File drop: close errors are not
reported, and dropping does **not** promise to switch outputs off. Call `set`
explicitly where output state matters. Do not replace camera/storage's stronger
fallible close or rollback contracts with this simpler LED lifetime.

The opt-in `m5stack-cores3-blinky` profile registers the red AXP2101 charge
indicator. Its native endpoint supports `ULEDIOC_SUPPORTED`, `ULEDIOC_SETLED`
and `ULEDIOC_SETALL`. Writes verify the PMIC register and return I/O failures.
Closing restores the saved LED mode; a restoration failure is logged and the
endpoint remains busy until reset. Charging settings are outside this endpoint.
The green download indicator has a separate hardware circuit.

`pico2w-blinky` binds the Pico 2 W's onboard GPIO0 on the CYW43439 through
the native USERLED endpoint. The interface must be up for register access,
so the selected native profile includes the wireless firmware; Wi-Fi
association is independent of LED control. Native I/O errors propagate
through `set`. The `wroom-blinky` profile uses the Freenove GPIO2 LED directly.

## Tests and evidence limits

```sh
NXRS_PLATFORM=mock cargo test --locked -p led
cargo test -p led --lib -- --test-threads=1
python3 tests/host/test-userled-ffi.py
CC=clang python3 tests/host/test-userled-ffi.py
NXRS_PLATFORM=mock cargo check -p led --target thumbv6m-none-eabi
python3 tools/check-architecture.py
```

The hosted workflow runs these checks and verifies mock selection. Rust tests
use real host files and fake controls to check competing opens, cleanup and reuse
after failures. Linux also checks that descriptors close. C tests use fake headers
to check request values, output arguments and error handling. These tests do not
establish target ABI compatibility, physical timing or native driver allocation.

The [Blinky walkthrough](../../website/guide/blinky.md) uses three physical
board profiles. WROOM's GPIO2 path completed repeated firmware execution in QEMU;
physical WROOM LED observation and Pico 2 W visible blinking remain unqualified.
The CoreS3 charge indicator was physically observed over three blink cycles,
with PMIC readback and approximately 0.51 seconds between transitions. A later
native build checked the current binding; a physical rerun remains outstanding.
The [Blinky qualification](https://github.com/yongkyuns/nxrs/pull/811)
confirmed target linking and ABI checks on all three profiles. See [the footprint reference](../../docs/rust-std-overhead.md#wroom-blinky-footprint)
for measured image size.

For footprint qualification, compare the same target/config/toolchain with a
std baseline, LED Rust path, and final helper/driver enabled. Record text/rodata,
data/bss, stack and steady-state allocations separately. The two small C helpers
and absence of new third-party dependencies do not establish a zero-overhead result.

## Sources and related contracts

The native commands/layout were reviewed at the repository's pinned NuttX
[USERLED header](https://github.com/apache/nuttx/blob/2b5c0de5e933281c209f954a63b99cf10c132346/include/nuttx/leds/userled.h).
See Rust [File](https://doc.rust-lang.org/std/fs/struct.File.html) and
[AsRawFd](https://doc.rust-lang.org/std/os/fd/trait.AsRawFd.html), the existing
[HAL architecture](../../docs/hal-platform-architecture.md),
[std qualification](../../docs/nuttx-std.md), and
[descriptor ownership](../../docs/nuttx-device-access.md#descriptor-ownership).
