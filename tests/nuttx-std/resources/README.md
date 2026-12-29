# NuttX resource-failure qualification

This separate test binary uses ordinary Rust `main()` and std. It is not a
production app, browser test, framework, or default memory/stack recommendation.
The shared browser/thread probe, both SDK patches, root toolchain and external
revisions are unchanged. Each invocation uses a fresh single-CPU RV32 kernel.
The build asserts the pinned 32-MiB RAM configuration; QEMU supplies 128 MiB.

## Required observations

- Two fresh resource-test boots. Each executes two bounded heap-pressure cycles:
  acquire/touch/check one-MiB buffers until a fallible allocation is rejected,
  release the held buffers, and successfully allocate/check a fresh buffer.
  Stack bookkeeping is fixed at 160 entries. Exceeding that limit is failure,
  not a reason to consume more memory. No formatting or infallible allocations
  are requested while pressure is held. These legal `Vec<u8>` layouts distinguish
  allocator rejection from capacity arithmetic overflow.
- Three legal 256-MiB thread-stack requests per resource boot must be rejected
  as OutOfMemory without executing their closures. A 64-KiB thread, bounded
  channel transfer and join must work after each rejection.
- Eight fresh boots cover every closed subset of descriptors 0, 1 and 2,
  including a no-close baseline. A test-only C fixture closes/verifies the
  requested descriptors BEFORE rustc's generated C-ABI main/std initialization.
  Rust verifies that a new open cannot steal a standard descriptor, closed stdin
  reads EOF, and repaired stdout/stderr accept writes. A separate console handle
  reports observations only AFTER those checks. The fixture verifies descriptor
  restoration after Rust returns, then restores its console for task teardown.
- One deliberate missing-close setup must be rejected BEFORE Rust entry. This
  guards against recording a clean start as successful closed-descriptor testing.
- All positive cases require exact reports, successful NSH return, and no panic;
  reports followed by a crash are failures. Existing external deadlines apply.

The pre-start C fixture is test fault injection, not an app launcher or a new
entry contract. It calls the compiler-generated Rust startup once; it never
calls the private handwritten Rust function or manually initializes std.

## Run

Use the prerequisites and explicit SDK-fix setting in `docs/nuttx-std.md`:

```sh
python3 tests/nuttx-std/run-resources.py --self-test
NUTTX_STD_COMPAT_FIXES=1 bash tests/nuttx-std/build.sh resources
python3 tests/nuttx-std/run-resources.py --image target/nuttx-resources/nuttx/nuttx
```

The original `build.sh` invocation still builds the shared threading probe.
The resource profile has separate temporary sources, SDK copy, Cargo artifacts,
ABI evidence, kernel and transcripts under `target/nuttx-resources`.
CI retains these as `nuttx-resource-qualification`. Runtime success must identify
an exact commit/run; adding these tests or compiling them is not qualification.

This is bounded finite-heap pressure and oversized-stack rejection, not arbitrary
heap fragmentation, leak freedom, total process-slot exhaustion, infallible-OOM
abort behavior, browser resource-failure coverage, or physical-board timing.
Rust `poll` is enabled only when its poll-specific observations among the 77
match the exact Cargo libc artifact; older SDKs without the fix do not qualify
poll. `ppoll` remains forbidden because its signal ABI is unqualified. Raw
`SIG_IGN` is still mismatched and contained by the std startup correction. The
`fcntl` descriptor-sanitization fallback remains in use; this remains
patched-SDK qualification.

## Retained crash reporting on ESP32-S3

The separate `retained-crash` command exercises actual fatal software resets
on two guest CPUs. Its ordinary Rust entry requests an impossible but legal
allocation, panics, calls `abort`, or corrupts the scheduler's configured
256-byte stack margin. A legal fallible allocation must return an error and
leave the kernel running. After every fatal reset the console must report the
correct task, CPU and cause, and return to NuttShell. The last ordinary reboot
must preserve the last record on each CPU as history, with no fresh crash.

```sh
cargo nxrs build --manifest-path tests/nuttx-std/resources/Cargo.toml \
  --target esp32s3_retained_crash --bin retained-crash \
  --command retained_crash --stack-size 8192 \
  --target-c-source tests/nuttx-std/resources/stack-margin-fault.c \
  --out target/retained-crash
python3 tests/nuttx-std/resources/retained-crash.py \
  --image target/retained-crash/nuttx/nuttx.merged.bin \
  --output target/retained-crash/console.log
```

Use the pinned ESP32-S3 QEMU tools. The runner uses single-threaded TCG with
both guest cores enabled, preserving the guest reset and RTC memory. After a
reset it waits for the full readline prompt and sends each command character
only after the previous character has been echoed. This keeps host pipe bursts
out of the limited UART receive FIFO during console startup. See the
[retained crash reporting contract](../../../docs/nuttx-memory-qualification.md#retained-crash-reporting)
for the reset behavior and physical qualification results.

For a physical CoreS3, use the same build command with `--target
cores3_retained_crash` and a separate `--out` directory. This profile enables
MWDT0 and RAM syslog at `/dev/kmsg`, uses both cores, and packages `nuttx.bin`.
Back up the flash sectors that the test will overwrite, then flash this image
using the normal CoreS3 procedure. Run the physical suite with pyserial 3.5.

```sh
PYTHONPATH=tests python3 tests/nuttx-std/resources/retained-crash-device.py \
  --port /dev/cu.usbmodem101 \
  --output target/cores3-retained-crash/console
```

The suite deliberately reconnects once to test retained history. It also arms
the actual watchdog for three seconds and leaves it unfed. Verify the target
USB port before running. Restore and verify the original flash after testing.

### Cortex-M33 compact record in SIL

The MPS2-AN521 fixture uses one CPU and the shared four-word record. It uses
reserved simulated RAM to exercise retention across QEMU resets, and runs the
same native Cortex-M33 exception capture used by RP2350. The CMSDK UART raises
an RX interrupt on arrival while that interrupt is enabled. When restoring
RX interrupts, the native driver also pends the RX handler for any byte that
arrived during masking, keeping the interactive console responsive.

```sh
cargo nxrs build --manifest-path tests/nuttx-std/resources/Cargo.toml \
  --target mps2_an521_retained_crash --bin retained-crash \
  --command retained_crash --stack-size 8192 \
  --target-c-source tests/nuttx-std/resources/stack-margin-fault.c \
  --target-c-source tests/nuttx-std/resources/compact-crash-storage.c \
  --out target/mps2-retained-crash
python3 tests/nuttx-std/resources/retained-crash.py \
  --machine mps2-an521 --qemu qemu-system-arm \
  --image target/mps2-retained-crash/nuttx/nuttx \
  --output target/mps2-retained-crash/console.log
```

### Pico 2 W hardware

Use the same physical build command with `--target pico2w_retained_crash`.
The two-core profile enables POWMAN crash retention and the RP2350 watchdog.
Back up and verify all flash using `picotool` in BOOTSEL, then program the
qualification image at `0x10000000`. Use the actual Pico USB console port.

```sh
PYTHONPATH=tests python3 tests/nuttx-std/resources/retained-crash-device.py \
  --board pico2w --port /dev/cu.usbmodem01 \
  --output target/pico2w-retained-crash/console
```

The runner reconnects to USB CDC after reset and checks the same failure kinds,
CPU, detail, PID and execution addresses. It expects the native forced reset
reason for software failures and timer expiry for the watchdog. The Pico's
compact record retains numeric context. Two complete physical runs verified
both-core reboot recovery, POWMAN retention and watchdog expiry. Restore and
verify the original flash after the test.
