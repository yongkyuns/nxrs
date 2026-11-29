# CoreS3 public time control qualification

This is the ESP32-S3 counterpart to the [MPS2 public API witness](../README.md).
It exercises the same `hal/time`, synchronous `service/time-sync`, `SystemTime`
and `Instant` paths. The isolated `esp32s3-time-sync` profile enables native
software timekeeping and adjustment while retaining the 1 ms scheduler tick.
Production profiles remain opt-in; this does not activate GNSS/NTP policy in
the motion-tracker application.

Three fresh CoreS3 QEMU boots pass the public contract with **2,616,670 paired
clock reads**, no reversal or correction-jump assertion failures, and all four
concurrent-sleep cases per boot. The maximum read bracket is **62.55 us** and
maximum adjacent-pair uncertainty budget is **75.513 us**, below the unchanged
500 us discrimination limit. The largest reported synchronized controller bound
is **255.974 us**, below the fixture's 1 ms requirement. These are controlled
emulator results; source observations are synthetic.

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
Sleep completion admits at most one scheduler tick early and 2% late plus the
measured read uncertainty. It does not establish unchanged sub-tick deadlines:
the roughly 600 us slew accumulated during a 1.25 s sleep is smaller than the
1 ms early allowance. Wall correction is checked separately against the
reference and pending-adjustment arithmetic.

The strict oracle's explicit `esp32s3-systimer` profile requires schema 2 and
29 ordered controller records. Default MPS2 schema/result behavior is retained.
The oracle has independent refusal controls for missing/reordered records,
metadata, field types, arithmetic, drift, insufficient action overlap,
early/late sleep and excessive uncertainty.

## Reproduce

Use the pinned ESP32-S3 toolchain and QEMU setup described in the
[UDP progress qualification](../../udp-progress/README.md), with the two emulator
patches described below. The retained bundle includes the exact qualified QEMU
executable, ROM, task-local shared libraries, source and build instructions.
Run from the repo root with the intended source committed and unchanged.
The build output may be reused by the normal frontend; each evidence/capture
output must be new.

```sh
python3 tests/nuttx-std/time-sync/cores3/capture.py fixture enabled \
  --build "$PWD/target/cores3-time/fixture" \
  --output "$PWD/target/cores3-time/evidence/fixture"
python3 tests/nuttx-std/time-sync/cores3/run.py \
  --image "$PWD/target/cores3-time/evidence/fixture/firmware/nuttx/nuttx" \
  --output "$PWD/target/cores3-time/evidence/target" --icount-shift 3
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
The host driver must match its recorded Git revision. Its revision is recorded
separately from the frozen firmware, so a new host diagnostic does not relabel
the image's source. The explicit shift-2 option preserves a diagnostic control;
the completed qualification uses shift 3.

### Emulator prerequisites and causal controls

The pinned source is Espressif QEMU `7411393a2f61e6f0b05af00276d30780769e0839`
(`esp-develop-9.2.2-20261109`). Apply these existing/new repository patches:

- [0001: Core 1 RUNSTALL](../../../../upstream/qemu/patches/0001-esp32s3-system-core1-runstall.patch)
  implements the system-controller register used by single-core NuttX startup.
  The machine still needs two modeled CPUs for its ROM address spaces. Without
  this patch, the unused CPU remains runnable and can consume a roughly 500 us
  instruction-count scheduling slot inside a paired read.
- [0003: SYSTIMER fractional ticks](../../../../upstream/qemu/patches/0003-esp-systimer-preserve-fractional-ticks.patch)
  calculates elapsed ticks as the difference between two scaled absolute times.
  The original model floors each read interval separately and discards its
  fractional tick. Dense reads therefore slow the modeled SYSTIMER. The fix
  adds no state and uses QEMU's overflow-safe multiply/divide helper.

The full firmware ELF and merged flash image are identical in every control:

| Emulator | Instruction time | Baseline mono/reference difference | Maximum baseline read bracket | Result |
| --- | ---: | ---: | ---: | --- |
| Distributed original and matched local original | 8 ns | -768,538 ns | 527,000 ns | Endpoint agreement fails |
| Local, patch 0003 only | 8 ns | +25 ns | 526,750 ns | Pair budget 538,435 ns fails |
| Local, patch 0003 only | 4 ns | +13 ns | 513,350 ns | Pair budget 520,280 ns fails |
| Local, patches 0001 and 0003 | 8 ns | -50 to +50 ns | 27,150 ns | Three complete boots pass |

The local original and patched builds share their compiler, configuration,
ROM and linked libraries. Changing only the SYSTIMER model restores endpoint
agreement; adding the existing Core 1 patch removes the fixed interruption.
No timing limit, guest image or product profile was changed to obtain the pass.
The failed logs retain their original assertion/console-deadline result plus register/stack and
disassembly diagnoses; those failures have no successful shell exit or completed
oracle result. No GDB observation is claimed.

[`qemu_check.py`](qemu_check.py) also compiles the actual pinned update, FLUSH
and load functions with QEMU's actual `CONFIG_INT128` multiply/divide branch.
Its independent arithmetic controls cover read partitioning, fractional phase,
nonzero base/load, 52-bit wrap and large timestamps under UBSan. The original
dense-read and signed-overflow controls fail as expected. These checks do not
qualify enable/disable or reset-time continuity; the fixture's counters stay
enabled throughout the measured lifetime.

### Matched Motion Tracker footprint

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
in the real product's current call graph. The measured pair is:

| Metric | Backend disabled | Backend enabled | Change |
| --- | ---: | ---: | ---: |
| Allocated flash | 823,440 B | 824,408 B | **+968 B** |
| Resident RAM | 160,524 B | 160,556 B | **+32 B** |
| `nuttx.bin` length | 938,552 B | 938,552 B | **0 B** |

Allocated flash counts loaded ELF sections once; resident RAM includes the
code/data and alignment resident in IRAM, DRAM and RTC memory. Dummy alias
sections and file padding are excluded. These are static allocations, not
runtime heap or stack peaks. Text grows within existing image alignment, so
the unchanged binary length does not mean zero linked growth.

Object-qualified maps account for the 968 B: clock inputs +526 B, existing
semaphore/signal/message-queue wait paths +573 B, other native literals -24 B,
application literal pooling -120 B and text alignment +13 B. Both Rust prelink
inputs are byte-identical. RAM replaces 16 B of `g_basetime` with 36 B of clock
state and adds 12 B of BSS alignment. There is no new worker, queue or heap allocation.

Both builds use source `92a5e51b36478dac0888b6547eb92a90889a0d43`, the same
normal frontend, output path, SDK, compilers, Rust package graph, size optimization
and trace-only backtrace settings. Only `CLOCK_TIMEKEEPING` and `CLOCK_ADJTIME`
are requested differently; their dependent defaults are recorded. The sole
changed staged native source is generated `config.h`. Each normal build passes
134 compatible standard ABI observations plus the preexisting unsupported
`SIG_IGN` observation.

The product currently has no `hal/time` or controller/NTP dependency and does
not link the unused `adjtime`, wall-set or HAL control entry points. This is
the **native read/commit backend prerequisite cost**, not the total cost of
product synchronization. The production profile still leaves the backend off.
GNSS/NTP orchestration and the full product control cost remain unmeasured here.

## Retained qualification

The [qualification record](results/qualification.json) and
[raw bundle](results/qualification-parts/) retain the three firmware builds,
normal receipts, complete maps, raw ABI objects, source inventories, target
captures, failed controls, exact emulator runtimes and source/build provenance.
The three matched local QEMU variants are included; the additional distributed
original control retains its pinned release identity and executable hash.
The fixture was compiled at `fd1d60524d80c4b756d749f260eedcf42ccadb37`; the
three successful captures use host driver
`052d8ccf6ffc05f11b350d33d5edca07bec28903`. The oracle, shared harness and
production time sources are unchanged between those revisions.

All 73 artifacts per build were independently rehashed. Before the prepared
native directories were removed, verification checked all 49,930 fixture and
50,120/50,122 product native receipt entries, and all 3,740 SDK entries against
their recorded bytes. Source inventories match the recorded Git trees and
normal build inputs. Later retained-artifact verification rechecks the saved
artifacts and explicitly cites those earlier live-native proofs; it does not
claim to rehash deleted build directories.

Reconstruct the raw bundle from the repository root:

```sh
(cd tests/nuttx-std/time-sync/cores3/results/qualification-parts && sha256sum -c SHA256SUMS)
mkdir -p target/cores3-time-retained
cat tests/nuttx-std/time-sync/cores3/results/qualification-parts/part-* \
  > target/cores3-time-qualification.tar.xz
(cd target && sha256sum -c ../tests/nuttx-std/time-sync/cores3/results/qualification.sha256)
tar -xJf target/cores3-time-qualification.tar.xz -C target/cores3-time-retained
(cd target/cores3-time-retained && sha256sum -c SHA256SUMS)
```

The bundle's `qemu/README.md` explains its runtime selection and source rebuild.
Select `qemu/runtime/qualified/bin` and `qemu/runtime/lib`, then replay the
retained firmware with the committed runner:

```sh
export LD_LIBRARY_PATH="$PWD/target/cores3-time-retained/qemu/runtime/lib${LD_LIBRARY_PATH:+:$LD_LIBRARY_PATH}"
export PATH="$PWD/target/cores3-time-retained/qemu/runtime/qualified/bin:$PATH"
python3 tests/nuttx-std/time-sync/cores3/run.py \
  --image "$PWD/target/cores3-time-retained/fixture/firmware/nuttx/nuttx" \
  --output "$PWD/target/cores3-time-replay" --icount-shift 3
```

The [independent verifier](results/verify.py) distinguishes full live-toolchain
verification from portable retained-artifact verification. Its `--help` lists
the explicit repository, prior-proof and historical-image-path arguments.
Saved records preserve their original absolute paths; relocation verifies the
new files by hash without editing historical commands or receipts.

The current default MPS2 oracle also reproduces all six historical result
dictionaries and their canonical JSON bytes exactly. That compatibility replay
does not claim a new MPS2 firmware build or target boot.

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
