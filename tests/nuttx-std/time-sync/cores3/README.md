# CoreS3 public time control qualification

This is the ESP32-S3 counterpart to the [MPS2 public API witness](../README.md).
It exercises the same `hal/time`, synchronous `service/time-sync`, `SystemTime`
and `Instant` paths. The isolated `esp32s3-time-sync` profile enables native
software timekeeping and adjustment while retaining the 1 ms scheduler tick.
Production profiles remain opt-in; this does not activate GNSS/NTP policy in
the motion-tracker application.

Patch 0151 lets the software timekeeping backend consume the existing
`ARCH_HAVE_HW_SYSTIME` elapsed timespec. It preserves ESP32-S3 SYSTIMER precision
instead of converting reads to scheduler ticks. The patch adds no architecture
timer hooks, worker, queue, allocation or public HAL API. Patch 0150 and the
legacy tick/mask path remain intact.

## Reference and contract

The fixture owns otherwise-unused TIMG1 timer0, using the 40 MHz XTAL divided
by two. This reference is a separate 54-bit counter and QEMU timer model from
the 16 MHz SYSTIMER used by the production clocks. Both advance on the same
QEMU virtual time. The reference has 50 ns counter steps; the fixture uses a
conservative 1 microsecond clock/read resolution bound, separately from the
1 millisecond scheduler tick. This is not a physical frequency comparison.

`reference.c` observes time only. It checks exclusive peripheral ownership,
enables the existing peripheral clock gate, takes a bounded latched counter
snapshot under a critical section, and releases the gate after all readers
have joined. It installs no interrupt or timer driver. An unavailable or busy
reference fails the fixture. The profile and compile guards exclude competing
TIMG1 timers/watchdog, SMP, RTC, PM and tickless operation.

The public Rust contract retains signed adjustment, query/replacement/cancel,
pre-epoch normalization, lifecycle and synchronous controller checks. Dense
observations must reject reversal and the old 500 microsecond staircase.
Four additional cases start a real Rust sleep on a joined worker, then issue
a positive slew, negative slew, forward step or backward step from the owner.
The entire clock action must occur inside the measured sleep interval.
The independent reference checks the requested duration, monotonic elapsed
time, wall change and post-wait pending adjustment. The scheduler allowance
cannot conceal a wall correction or step.

The strict oracle's explicit `esp32s3-systimer` profile requires schema 2 and
29 ordered controller records. Default MPS2 schema/result behavior is retained.
The oracle has independent refusal controls for missing/reordered records,
metadata, field types, arithmetic, drift, insufficient action overlap,
early/late sleep and excessive uncertainty.

## Reproduce

Use the pinned ESP32-S3 toolchain and QEMU setup described in the
[UDP progress qualification](../../udp-progress/README.md). Run from the repo
root with the intended source committed and unchanged. The build output may
be reused by the normal frontend; each evidence/capture output must be new.

```sh
python3 tests/nuttx-std/time-sync/cores3/capture.py fixture enabled \
  --build "$PWD/target/cores3-time/fixture" \
  --output "$PWD/target/cores3-time/evidence/fixture"
python3 tests/nuttx-std/time-sync/cores3/run.py \
  --image "$PWD/target/cores3-time/evidence/fixture/firmware/nuttx/nuttx" \
  --output "$PWD/target/cores3-time/evidence/target"
```

The capture driver invokes `cargo nxrs build` with the explicit profile,
`controller` feature, size optimization, and fixture C reference. It records
the exact five ESP HAL include directories in `NXRS_TARGET_C_FLAGS`; these
headers come from the frontend's prepared, pinned native SDK. No generated
native tree or hidden Kconfig capability is manually modified.

The runner verifies the normal build's kernel, sibling merged flash image,
resolved configuration, target ABI, patch ledgers and selected production
providers before and after execution. It runs three fresh kernels by default
with `-accel tcg,thread=single -icount shift=3,sleep=off`, requires an explicit
NuttX shell identity and successful NSH exit status, and retains complete
serial logs, actual emulator arguments, image hashes and oracle results.

For the product cost, build the unchanged full motion-tracker profile twice
at the same source revision and output path. Only the two clock backend
Kconfig settings differ; freeze each result before the next build:

```sh
python3 tests/nuttx-std/time-sync/cores3/capture.py product disabled \
  --build "$PWD/target/cores3-time/product" \
  --output "$PWD/target/cores3-time/evidence/product-disabled"
python3 tests/nuttx-std/time-sync/cores3/capture.py product enabled \
  --build "$PWD/target/cores3-time/product" \
  --output "$PWD/target/cores3-time/evidence/product-enabled"
```

This pair measures the cost of enabling the native clock discipline backend
in the real product. It does not measure GNSS/NTP orchestration or claim that
the product has selected a time-source controller. Compare allocated flash,
resident RAM and binary length separately, with complete ELF sections and
map/symbol attribution. Match source, frontend, SDK, compiler, release options
and all unrelated native input fields before subtracting.

Useful source/oracle gates:

```sh
python3 tools/check-architecture.py
python3 -m unittest discover -s tests/host -p test_architecture.py
python3 -m unittest discover -s tests/host -p test_clock_timekeeping.py
python3 -m unittest discover -s tests/host -p test_time_hal_native.py
python3 -m unittest discover -s tests/host -p test_platform_profiles.py
python3 -m unittest discover -s tests/nuttx-std/time-sync -p 'test_*.py'
python3 tests/nuttx-std/udp-progress/run.py --self-test
```

## Limits

The instruction-count clock advances eight virtual nanoseconds per guest
instruction. It is repeatable emulator qualification, not cycle-accurate or
physical oscillator measurement. It does not qualify RTC retention, deep
sleep, physical source quality, protected builds or another board.

The hardware source continues to own monotonicity, rollover extension and
sleep continuity. Patch 0151 rejects malformed, overflowing or failed source
reads and samples earlier than the last committed epoch without changing
clock state. Read-only projections keep no extra watermark, so this is not
general detection of every intermediate raw-source regression. The existing
unextended 52-bit SYSTIMER at 16 MHz wraps after about 8.9 years; this slice
does not extend that counter or add sleep restoration.

Historical MPS2 captures stay bound to their recorded revision. Use their
documented checkout when replaying the frozen source-manifest verifier;
updating the shared fixture does not relabel old execution evidence.
