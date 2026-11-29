# ESP32-S3 system-clock qualification

This fixture checks the `hal/time` controls on the periodic ESP32-S3 SYSTIMER
path. Patch 0153 supplies the native tick and mask hooks required by the
repaired NuttX software clock. The ordinary Rust `SystemTime`, `Instant` and
sleep interfaces stay unchanged. Product profiles do not enable this backend
as part of the qualification.

## Counter and measurement contract

The patch shares the existing coherent SYSTIMER read between monotonic time
and the new scheduler-tick input. At the product's 1 ms tick, `Instant` retains
the finer hardware read while software realtime advances from 1 ms raw
increments. The patch adds no state, lock, worker, queue or allocation.

The supported lifetime is one continuous, pre-wrap 52-bit SYSTIMER epoch,
approximately 8.9 years. Hardware rollover, counter reset and suspend restoration
are not supported by this path. A full-width software mask does not establish
a power-of-two rollover after conversion to scheduler ticks.

The test-only reference uses TIMG1 timer1 at APB 80 MHz / 80 = 1 MHz. It is a
different counter from the system clock, but both belong to the same emulator;
this does not measure physical oscillator accuracy. The adapter checks its
frequency, reset and ownership conditions, never resets the timer group, and
stops only its timer at teardown. The shared group clock stays enabled for any
watchdog consumer. The profile disables SMP, system power management, hardware
RTC and the timer's normal driver owner.

`esp_time` reserves a 16 KiB entry stack and an 8 KiB concurrent sleeper stack.
These are fixture reservations, not additional production tasks or measured
stack high-water values. It checks:

- Exclusive admission, seed readback, lease release/reacquisition, and set clearing
  a pending adjustment.
- Six-second baseline, positive and negative read loops. A 4 ms request produces
  an expected 3 ms correction at 500 ppm, larger than the approximately 2 ms
  endpoint uncertainty of the 1 ms path.
- Every observed wall/monotonic reversal, bounded adjacent correction changes,
  elapsed-time agreement, pending progress, signed replacement, rejection and
  cancellation.
- Four concurrent 600 ms sleeps spanning signed corrections and explicit
  forward/backward 3-second wall steps. Actual wall shifts and action timing
  are checked against the separate reference.

The runner reconstructs uncertainty from raw reference brackets, verifies the
complete record order and shell result, and binds both the ELF and actual
merged flash image to the normal build receipt. The 1 ms configuration does
not establish submillisecond correction smoothness, physical scheduling bounds,
RTC retention or actual deep sleep.

## Completed target checks

The [qualification record](results/qualification.json) binds three normal
firmware builds, the two smoke boots and three complete controlled contract
boots. Each build passes 134 compatible standard ABI observations and records
the existing unsupported raw `SIG_IGN` observation; the raw native/Rust object
values are retained and checked against all 135 reported values.

The three contract boots contain **9 dense phases, 4,055,141 paired reads and
12 concurrent waits**. There are no observed wall/monotonic reversals or
correction-jump violations. Maximum read span is **28 us**; the largest
adjacent-pair bound is 2,041,012 ns and phase endpoint bound is 2,023,000 ns.
The maximum six-second `Instant`/reference difference is 625 ns. These figures
describe the controlled emulator, not physical accuracy. The 600 ms waits span
601.109–601.404 ms on the reference.

Positive and negative requests retain approximately 1,000 us after their
six-second phases. Query and cancellation residuals agree within the raw
bracket-derived 3 us bounds. Signed 2,500,123 us replacement, rejected overflow,
exclusive ownership, drop/reopen behavior and set-clears-adjustment pass.
The runner also rejects incomplete, reordered, contradictory and corrupted
captures, including no-op slews and incorrect cancellation returns.

### Emulator correction and unchanged-image controls

The original QEMU SYSTIMER model converts each elapsed interval to whole
16 MHz ticks, then rebases to the current virtual time. Every update loses its
fractional tick. Dense reads therefore slow the emulated counter; instruction
counting alone does not fix it. The independent TIMG reference exposes that
read-frequency bias.

All rows below use the **same firmware image**. Failed captures are retained;
their panic is followed by the external console deadline.

| Emulator control | Reference interval | `Instant` interval | Result |
| --- | ---: | ---: | --- |
| Release, ordinary execution | 6.000023500 s | 5.989654063 s | Failed; read span also reached 9.956 ms |
| Release, instruction counting | 6.000012000 s | 5.976243000 s | Failed elapsed-time bound |
| Existing tracker patches 0001/0002, instruction counting | 6.000000000 s | 5.961732812 s | Failed elapsed-time bound |
| Tracker plus 0003, instruction counting | Three complete boots | Maximum phase error 625 ns | Passed all contract checks |

[QEMU patch 0003](../../../upstream/qemu/patches/0003-esp-systimer-preserve-fractional-ticks.patch)
subtracts overflow-safe absolute tick positions. The fractional oscillator
phase survives arbitrary read partitions without new retained state. The
original counter/load/flush code and exact arithmetic helper are preserved in
the [offline regression](../../host/test_qemu_systimer.py), with upstream
revision, hashes and license notices. Its three UBSan groups demonstrate the
original failure and cover dense/sparse equivalence, loaded offsets, masking
and large timestamps. These model checks do not expand the native backend's
pre-wrap or power-management contract.

The normal emulator build applies this patch after the existing core-1 and
UART fixes. An [independent review](results/review/qemu.json) reconstructed
the recorded source postimages and verified the actual executable and build
inputs. Firmware and timing bounds were unchanged throughout these controls.

## Reproduce

Run from the repository root after initializing the pinned NuttX submodules
and installing the tools in `tools/install-qemu-tools.sh`. Use the repository's
pinned host Cargo and a Python environment with the workflow's NuttX build
dependencies. The target frontend prepares and validates its own native inputs.

```sh
source target/qemu-tools/environment.sh
tools/build-tracker-qemu.sh target/tracker-qemu
clock_build="$PWD/target/esp32s3-time-contract"
clock_sdk="$clock_build/nuttx/arch/xtensa/src/chip/esp-hal-3rdparty/components"
export NXRS_TARGET_C_FLAGS="-I$clock_sdk/esp_hw_support/include -I$clock_sdk/esp_common/include -I$clock_sdk/soc/esp32s3/include -I$clock_sdk/soc/esp32s3/register"
cargo nxrs build --manifest-path tests/nuttx-std/esp32s3-time/Cargo.toml \
  --profile esp32s3-time-sync --overlay tests/nuttx-std/esp32s3-time/slew.conf \
  --target-c-source tests/nuttx-std/esp32s3-time/reference.c \
  --size-optimized --out "$clock_build"
python3 tests/nuttx-std/esp32s3-time/run.py \
  --image "$clock_build/nuttx/nuttx" --qemu-dir target/tracker-qemu \
  --output "$clock_build/captures"
unset NXRS_TARGET_C_FLAGS
```

The fixture-only include paths use the normal frontend's native environment
input. They expose the configured SDK's clock and register headers to the
reference helper; no register definitions are copied into the fixture.

The contract runner uses `-icount shift=3,sleep=off`, so each guest instruction
advances virtual time by 8 ns. The source-built emulator includes the local
SYSTIMER fractional-tick correction described below. `--qemu-dir` selects both
its executable and ROM directory. The binary release installed by
`install-qemu-tools.sh` does not include that correction. Use `--uncontrolled`
only to inspect ordinary emulator timing without instruction counting.

Three fresh boots run by default. Host execution refuses to run and exits 2;
it cannot change the host clock. Native and transcript regression checks are:

```sh
python3 -m unittest discover -s tests/host -p test_esp32s3_timekeeping.py -v
python3 -m unittest discover -s tests/host -p test_clock_timekeeping.py -v
python3 -m unittest discover -s tests/host -p test_qemu_systimer.py -v
python3 tests/nuttx-std/esp32s3-time/run.py --self-test
```

## Matched release consumer

The separate [minimal consumer](footprint/src/main.rs) exercises the actual
time HAL without the dense measurement loop, reference timer or additional
thread. Build the identical source first with the step-only profile and then
with the `slew.conf` overlay. Keep the checkout, output path, tools and release
settings the same, and retain each completed build before the next replaces
its receipts.

```sh
cargo nxrs build --manifest-path tests/nuttx-std/esp32s3-time/footprint/Cargo.toml \
  --profile esp32s3-time-sync --size-optimized --out target/esp32s3-time-size
python3 tests/nuttx-std/esp32s3-time/run.py --footprint --repeat 1 \
  --image target/esp32s3-time-size/nuttx/nuttx \
  --output target/esp32s3-time-size/captures
# Retain this completed build before rebuilding the same output with:
cargo nxrs build --manifest-path tests/nuttx-std/esp32s3-time/footprint/Cargo.toml \
  --profile esp32s3-time-sync --overlay tests/nuttx-std/esp32s3-time/slew.conf \
  --size-optimized --out target/esp32s3-time-size
```

This comparison measures enabling the software clock and its HAL adjustment
path for a minimal consumer. It is not a full Motion Tracker synchronization
delta: the product does not yet consume the clock controller or admitted NTP
sources. Report allocated flash, resident static RAM and firmware-file length
separately. Runtime heap and stack peaks require separate measurements.

The completed pair uses the same source, output directory, compiled frontend,
native compiler, SDK inputs and release settings. Both normal builds pass 134
compatible ABI observations plus the existing explicitly unsupported raw
`SIG_IGN` observation. Both images pass a fresh QEMU smoke boot.

| Metric | Step only | Software adjustment | Change |
| --- | ---: | ---: | ---: |
| Allocated flash | 166,334 B | 167,510 B | **+1,176 B** |
| Resident static RAM | 50,152 B | 50,184 B | **+32 B** |
| `nuttx.bin` length | 213,204 B | 213,204 B | **0 B** |

The [complete comparison](results/footprint/comparison.json) reconciles the
actual ELF sections and link-map object ranges. The enabled generic software
clock adds 1,304 B of code and 44 B of BSS; old clock paths shrink or disappear,
and the timer object grows by 47 B. The net RAM change is 44 B of software-clock
state minus 16 B of old state plus 4 B of alignment. Patch 0153 itself has no
retained state. Other changed caller/clock code and alignment account for the
remaining flash delta.

Flash text begins at file offset 65,536 in both images; read-only flash data
begins at 196,608. The added text consumes existing alignment space, explaining
the unchanged image length. Physical IRAM and initialized data count toward
both flash and resident RAM; linker aliases are excluded. An
[independent review](results/review/footprint.json) rehashes the retained pair,
recomputes the ELF totals and confirms every unowned map byte is explicit
linker fill. No runtime heap or stack peak is inferred from these numbers.

## Retained evidence and replay

The [raw archive parts](results/qualification-parts/) reconstruct a 9,033,400 B
archive containing **1,223 files**. It includes all three ELFs, firmware images
and maps; normal receipts and configurations; raw ABI objects; consumed source
snapshots; build logs; positive and failed captures; exact replay drivers; and
emulator source/build identities. SDK/Cargo caches and emulator executables
are excluded. Rebuild the pinned emulator using the command above.

These builds started from `a4576b3be23f26e527e0529fb9a9e923b580b132` with the
new source still uncommitted. That commit alone is not their source identity.
All retained prepared and application sources were rehashed against the final
working tree. The two footprint snapshots have identical sources, 274 prepared
inputs and 3,740 SDK identities; only the intended configuration and associated
profile fingerprint differ. The reference helper's source, object, actual
include flags and normal build identity are retained for the contract image.

From the repository root:

```sh
(cd tests/nuttx-std/esp32s3-time/results/qualification-parts && sha256sum -c SHA256SUMS)
cat tests/nuttx-std/esp32s3-time/results/qualification-parts/part-* \
  > target/time490-qualification.tar.xz
(cd target && sha256sum -c ../tests/nuttx-std/esp32s3-time/results/qualification.sha256)
mkdir -p target/time490-replay
tar -xJf target/time490-qualification.tar.xz -C target/time490-replay
(cd target/time490-replay && sha256sum -c SHA256SUMS)
python3 target/time490-replay/replay-source/tests/nuttx-std/esp32s3-time/evidence.py \
  --repo target/time490-replay/replay-source compare \
  --before target/time490-replay/step --after target/time490-replay/slew \
  --out target/time490-replay-comparison.json
python3 target/time490-replay/replay-source/tests/nuttx-std/esp32s3-time/evidence.py \
  verify --retained target/time490-replay/contract
python3 target/time490-replay/replay-source/tests/nuttx-std/esp32s3-time/run.py \
  --image target/time490-replay/contract/firmware/nuttx/nuttx \
  --qemu-dir target/tracker-qemu --output target/time490-replay-captures --repeat 1
```

The [delivery verification](results/archive-replay/verification.json) records
the checksum and normal-receipt replay, the independently reproduced footprint
JSON, and a fresh boot of the extracted image using the archived runner.
Physical GNSS provenance, oscillator accuracy, RTC retention, reset/wake
integration, SMP and product source admission remain open. ROM image-hash
warnings and unavailable optional GDB diagnostics remain visible in the raw
captures; there is no secure-boot claim.
