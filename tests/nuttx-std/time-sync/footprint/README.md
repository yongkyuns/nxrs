# Optimized time-controller consumer

This small consumer measures a single-source `Controller<C, 1>` with the real
NuttX time HAL. The baseline retains `std` clock reads and a wait; the enabled
variant adds controller construction, seeding, observation, polling and
suspend/resume. Runtime observations and returned status cross `black_box`
boundaries so the compiler retains their validation and state handling. Its
policy and source count are fixed, as they can be in a product.

The consumer has no formatted transcript, independent timer or dense observation
loop. Its exit status also provides a small target smoke check: accepted API
calls, a synchronized readback after a 2 ms correction, and a synchronized
readback after suspend/resume and a fresh observation. This does not replace the
full behavioral fixture, establish a source's accuracy or qualify physical RTC
retention. The consumer's error handling and inlined production code are part
of its linked image cost.

Both variants already enable the repaired software `CLOCK_TIMEKEEPING` and
`CLOCK_ADJTIME` backend. This measures adding the client and the native functions
it makes reachable; it excludes the cost of enabling that backend in a product
that previously used a different clock configuration.

## Reproduce

Use the toolchain setup from the [clock fixture](../../clock-control/README.md#reproduce).
From the repository root, build both variants with the same source and native
configuration. The normal frontend's `--size-optimized` option is required:
without it the frontend disables LTO despite the Cargo manifest's setting.

```sh
export MAKEFLAGS="EXTRALINKCMDS=--wrap=systick_initialize"
cargo nxrs build \
  --manifest-path tests/nuttx-std/time-sync/footprint/Cargo.toml \
  --profile mps2-an521-time-size --size-optimized \
  --target-c-source tests/nuttx-std/clock-control/qemu_systick_clock.c \
  --out /dev/shm/time-size-baseline
cargo nxrs build \
  --manifest-path tests/nuttx-std/time-sync/footprint/Cargo.toml \
  --profile mps2-an521-time-size --size-optimized --features controller \
  --target-c-source tests/nuttx-std/clock-control/qemu_systick_clock.c \
  --out /dev/shm/time-size-controller
```

The explicit QEMU-only SysTick correction is the same in both variants. Native
C uses `-Os`; Rust uses `opt-level=z`, fat LTO, one codegen unit and immediate
panic abort. The frontend retains ELF symbols for analysis; they are excluded
from allocated flash accounting. Native assertions, symbol debugging and
backtrace instrumentation are disabled in this profile.

Compare `image-size.txt` and `nuttx/nuttx.bin` only after checking effective
configuration, compiler, native build inputs and dependency selection. Linked
flash is `.text + .rodata + .ARM.extab + .ARM.exidx + .data`; static RAM is
`.data + .bss`. These values do not measure peak heap or stack use. No product
currently consumes this service, so this fixture bounds a specific small client
rather than establishing the marginal cost in a deployed product.

## Historical measurements

The [retained comparison](https://github.com/yongkyuns/nxrs/tree/299f160157e92a8ee9520bb3de5355bda156ee07/tests/nuttx-std/time-sync/footprint)
contains the exact build inputs, console captures and section sizes for the
original controller and its arithmetic optimization.

| Measurement | Std baseline | Original controller | Optimized controller |
| --- | ---: | ---: | ---: |
| Linked flash and unpadded image | 116,516 B | 127,192 B | 124,088 B |
| Static data + BSS | 10,596 B | 10,608 B | 10,608 B |

All three builds passed their ABI checks and a fresh QEMU boot. The controller
variants passed seed, correction readback, and suspend/resume.
