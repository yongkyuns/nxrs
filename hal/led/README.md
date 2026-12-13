# LED capability

`led::open()` acquires the profile-selected LED set through a portable synchronous
API. One owner controls the configured endpoint until it drops; a competing open
returns `Busy`, including from another task. No worker or queue is introduced.

```text
portable caller -> nxrs-led -> selected Rust provider
                                  | File / OpenOptions (ownership + open/close)
                                  | two private controls -> NuttX ioctl -> USERLED
```

The single `nxrs-led` crate owns `Led`, `LedSet`, and shared `DeviceError`.
The selected profile admits one private provider; unbound builds report
`Unsupported`. `mock` owns allocation-free in-memory state. `nuttx` owns a
standard `File`; only
`ULEDIOC_SUPPORTED` and `ULEDIOC_SETLED` need C in `src/platform/nuttx/ffi/`.
Both providers share the capability's single atomic admission guard. There is no
runtime registry, additional worker, or third-party dependency. C contains neither policy nor descriptor
ownership. Rust validates supported indices and maps errors.

A portable caller imports only the facade and trait:

```rust,ignore
use led::Led;
let mut leds = led::open()?;
leds.set(0, true)?;
leds.set(0, false)?;
```

The mask denotes supported logical indices, not current output state. Invalid
indices (32 or greater) produce `InvalidData`; absent indices produce
`Unsupported` without calling the driver. The provider caches the supported mask
at acquisition. Admission happens before opening or querying the native device.
Failed open or configuration releases the reservation; normal Drop destroys the
`File` before releasing it. The guard protects all callers of this HAL, including
the retained `UserLeds::open()` entry point. Native code that opens the device
directly remains outside this ownership contract. No hard latency bound is claimed.

Explicit `MockLeds::new()` values remain independent test fixtures, separate from
the global `open()` API. On a core-only target without atomic compare/exchange,
global mock acquisition returns `Unsupported`; independent fixtures still work.
NXRS does not invent an unqualified interrupt critical section or add an atomic
emulation dependency merely to make that fixture act like a physical singleton.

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

## Tests and evidence limits

```sh
NXRS_PLATFORM=mock cargo test --locked -p nxrs-led
cargo test -p nxrs-led --lib -- --test-threads=1
python3 tests/host/test-userled-ffi.py
CC=clang python3 tests/host/test-userled-ffi.py
NXRS_PLATFORM=mock cargo check -p nxrs-led --target thumbv6m-none-eabi
python3 tools/check-architecture.py
```

The hosted workflow runs these checks and verifies the emitted mock provider
cfg. Rust provider tests check competing task acquisition, descriptor
release, and reopening after setup failures. They use a real host File with
fake control functions; Linux additionally checks descriptor cleanup. C tests
compile the actual helper against deliberately fake headers to check request,
pointer/payload, success/stale errno, failure output, and no-retry behavior.
Neither is a NuttX target ABI test. These ownership tests do not establish physical
LED timing, a linked size delta, or allocation behavior in the native driver.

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
[descriptor ownership](../../docs/nuttx-ownership.md).
