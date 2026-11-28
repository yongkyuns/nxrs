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

## Results

The [retained comparison](results.json) identifies the source bytes, each image,
the complete normal-build receipts and the actual configured compiler flags.
Original service sources come from commit `52dbed01`. The revised build changes
only the service arithmetic and its host tests; the native backend, small client,
policy, source count and release settings remain the same.

| Measurement | Std baseline | Original controller | Revised controller |
| --- | ---: | ---: | ---: |
| Linked flash | 116,516 B | 127,192 B | 124,088 B |
| Unpadded image | 116,516 B | 127,192 B | 124,088 B |
| Static data + BSS | 10,596 B | 10,608 B | 10,608 B |
| Flash added over baseline | — | 10,676 B | 7,572 B |

The arithmetic change saves **3,104 bytes**, or **29.1% of the original client's
incremental flash cost**. Static RAM remains 12 bytes above the baseline. It does
not add workers, queues or heap allocation. These are measurements of this
single-source client; more sources and actual product integration need their
own measurement.

The linked `poll` function shrinks from 5,548 to 3,944 bytes. The old 720-byte
nanosecond conversion helper disappears, and the ratio helper shrinks from
936 to 268 bytes. Other changes in generated code and alignment account for
the remaining net difference. The earlier fixture's 20,012-byte increase uses
a different workload and optimization configuration and remains a separate
historical result.

All three normal builds passed 134 target ABI checks. Each frozen image passed
one fresh QEMU boot; both controller images passed the correction/readback and
suspend/resume smoke checks. The [baseline](baseline-console.log),
[original](original-console.log) and [revised](optimized-console.log) console
captures retain the shell's successful exit status. Exact section reports are
retained for the [baseline](baseline-size.txt), [original](original-size.txt)
and [revised](optimized-size.txt) images.

The complete normal-receipt input comparison differs only in the intentional
Cargo feature list between baseline and original; original and revised native
inputs match exactly. Source manifests differ only in the two service Rust
files. The ELF, raw image, map, configuration and original normal receipts were
archived and rehashed before reusing the working output. Their hashes and local
archive locations are in the comparison; generated binaries and complete
receipts are not checked into Git. The supported `NXRS_SHARED_CARGO_TARGET_DIR`
setting retained compilation caches across normal frontend builds.
