# Production time API qualification

This fixture exercises `hal/time` and the synchronous `service/time-sync`
controller through their public Rust APIs. Ordinary wall-clock and monotonic
reads use `SystemTime` and `Instant`; no fixture C wrapper sets or adjusts time.
The only fixture native code observes the independent APB timer and applies
the already documented QEMU SysTick constructor correction.

The explicit `mps2-an521-time-sync` qualification profile binds `time` to NuttX.
Both image variants use the same software timekeeping configuration, public
adjustment API, 100 microsecond scheduler tick, release settings and toolchain.
The additive `controller` Cargo feature includes the production crates and
their target contract checks. With that feature disabled, the same Rust entry
and observation loop form a `std` baseline. It does not select a different HAL
implementation.

## Build and capture

Use the pinned toolchain setup in the
[clock qualification instructions](../clock-control/README.md#reproduce), and
run from the repository root. Each output must be new. Build sequentially on
memory-constrained hosts:

```sh
python3 tests/nuttx-std/time-sync/workflow.py build \
  --variant baseline --out /dev/shm/nxrs-time-sync/baseline
python3 tests/nuttx-std/time-sync/workflow.py run \
  --build /dev/shm/nxrs-time-sync/baseline
python3 tests/nuttx-std/time-sync/workflow.py build \
  --variant controller --out /dev/shm/nxrs-time-sync/controller
python3 tests/nuttx-std/time-sync/workflow.py run \
  --build /dev/shm/nxrs-time-sync/controller
python3 tests/nuttx-std/time-sync/workflow.py compare \
  --baseline /dev/shm/nxrs-time-sync/baseline \
  --controller /dev/shm/nxrs-time-sync/controller \
  --out /dev/shm/nxrs-time-sync/footprint.json
```

The workflow invokes the normal `cargo nxrs build` frontend. It retains the
resolved profile, selected dependency graph, effective configuration, target
ABI report, native and std patch ledgers, compiler identities, linked image
sections, raw image and source hashes. The enabled build must resolve both
production time crates; the baseline must resolve neither. Capture refuses a
stale source or changed image, starts three fresh QEMU kernels by default, and
requires a complete strict transcript and successful NSH status from each.

## Observed contracts

The common Rust observation loop brackets `SystemTime` and `Instant` reads with
the independent APB counter. It checks every adjacent pair for reversal and a
correction jump; the allowed bound is two scheduler ticks, measured read spans
and the 500 ppm elapsed correction budget. The bound must remain below the
previous backend's 500 microsecond staircase. The transcript records extrema
and sample counts rather than every individual read.

The production HAL checks include exclusive admission, fractional pre-epoch
normalization, positive and negative corrections, query/cancel semantics,
signed whole-second residuals, rejection without state mutation, and explicit
lease and set-time lifecycle behavior. Controller checks use the same real
HAL. Policy failure combinations remain covered by the service's portable
tests with explicit fake controls.

The comparison reports linked flash sections, unpadded binary length and
static data/BSS independently. It checks identical effective NuttX
configuration, compiler identities, std patch identity, source set and native
environment before subtracting. This is a complete Rust integration-image
delta including the enabled assertions, not a measurement isolating only the
service's machine code. Runtime heap and task-stack usage are not inferred
from linked sections.

## Historical results

The original Cortex-M33 QEMU runs passed three fresh boots per variant and
checked 1,330,106 controller read pairs. The raw captures, generated receipts and
replay instructions live at the [tested revision](https://github.com/yongkyuns/nxrs/tree/52dbed01c0896ad53d8daa499738f2352338dbfd/tests/nuttx-std/time-sync).
The [release footprint consumer](footprint/README.md) measures the smaller
single-source integration under matched release settings.

## Limits

QEMU runs with `-icount shift=3,sleep=off`: each guest instruction advances
virtual time by eight nanoseconds. This supplies a repeatable virtual-time
contract test, not a physical timing or cycle-accurate measurement. The APB
timer wraps after about 214 seconds; the fixture enforces a shorter 60-second
lifetime. The selected image has no RTC. These tests do not establish RTC
write success, retention, deep-sleep behavior, oscillator accuracy, GNSS/NTP
source quality, protected-build behavior or support on another board. The
older [backend qualification](../time-adjustment/README.md) remains separate
and unchanged.
