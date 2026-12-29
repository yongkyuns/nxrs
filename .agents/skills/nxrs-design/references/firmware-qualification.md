# Firmware qualification and measurement

Start from [the test index](../../../../tests/README.md),
[RTOS characterization](../../../../docs/rtos-characterization.md) and the
owning product workflow. Select the smallest evidence set that answers the
changed contract. Reuse fixtures instead of creating an unrelated test framework.

## Define evidence before implementation

Record the observable requirement and baseline: app/profile/target, revision,
workload (rates, payloads, interference), clocks, effective config, SDK/compiler,
lockfile/features, memory placement and optimization. State estimated cost,
acceptance threshold and its source. Do not invent universal CPU, latency or
memory limits. Use the [first-principles budget](../SKILL.md#first-principles-performance-budgets)
for consequential low-level changes. Compare equivalent behavior with matched
settings; disclose unavoidable config differences as deployment cost rather
than an isolated improvement.

Choose an independent observation: protocol trace, known input/output,
transaction count, independent timestamp, external instrument or lifecycle
contract. Assert stable correctness invariants rather than fragile wall-clock
limits on arbitrary CI hosts. Select relevant negative controls: invalid
resources, partial start, overload, timeout, disconnect, preemption, blocked
cancel, pending completion, teardown and reopen.

## Isolate performance

Use the [debug skill](../../nxrs-debug/SKILL.md) to establish the symptom.

| Stage | Evidence |
| --- | --- |
| Device/bus | Actual cadence, wire bytes/transactions, FIFO fill/loss, contention, controller completion |
| IRQ/scheduler | Deferred work, runnable-to-running delay, priorities, core placement, competing load |
| Active work | CPU cycles/time, parsing/copies, synchronization, allocation, cache/memory effects |
| Delivery | Admission/loss, depth, freshness, consumer work, drain and cancellation latency |

Do not equate elapsed bus-call time with bus bandwidth or worker wall time
with CPU usage. Use counters, scheduler traces, bounded markers, GPIO and
external instruments as appropriate. Inspect optimized code and actual transfer
counts for tight paths. Account for clock resolution, wrap, cross-core alignment
and probe overhead. Report useful delivered work, not merely average time.

For example, on a dual-IMU product with substantial CPU load, confirm sample
continuity and cadence; separate FIFO transactions, IRQ/wake, parsing, publish
and other load. Compare batching or transport changes at equal delivered rates
and loss policy, including added latency and memory. Do not change priorities,
threads, DMA or queues without evidence of the relevant bottleneck.

## Select the qualification boundary

| Question | Existing path |
| --- | --- |
| Portable contract | Focused Cargo tests, architecture checks, independent caller/negative controls |
| Selected native ABI/resources | `cargo nxrs build`, effective Kconfig, native headers, linker artifacts and receipts; [build system](../../../../docs/build-system.md) |
| Priority progress, overload, joined shutdown | [Owner qualification](../../../../tests/owner-qualification/README.md), relevant [QEMU](../../../../docs/emulation.md#nuttx-qemu) fixtures |
| Allocations, image, stack and OS heap | [Allocation measurements](../../../../docs/memory-qualification.md), [footprint](../../../../docs/rust-std-footprint.md), [NuttX diagnostics](../../../../docs/nuttx-memory-qualification.md) |
| Electrical, IRQ, DMA/cache, power and real-time properties | Selected physical board and representative product load, device/BSP documents, appropriate external measurements |

Prefer existing `probe` and documented diagnostic profiles. Check target
limitations, especially diagnostic clock/SMP constraints, before enabling traces.
A trace with dropped events is incomplete. Separate instrumented allocation/
trace runs from timing and production image comparisons where probes perturb
the workload. Rust allocation counters exclude some native allocations and
stack use. QEMU cannot establish physical sensor timing, wiring, cache/DMA
coherency or energy use by itself.

## Report decision-ready results

For relevant dimensions record before/after values, units and deltas: delivered
cadence and loss; per-core active CPU or cycles per useful event; latency
distribution, observed maximum, deadline misses and load/run duration; linked
flash/loadable image and static RAM, separately from stack reservation/use,
retained/peak heap and lifecycle allocation calls. Use final linked sections/
image, not archive or debug ELF sizes. Account for native heap, padding,
placement and reserved pools where applicable. Keep worst observed latency
distinct from a proven bound.

Retain exact commands, revisions, config/build receipts and raw observations
with the existing evidence owner. Explain the mechanism, requirement outcome,
tradeoffs and limits. If hardware, tools or matching baselines are unavailable,
report the specific remaining experiment rather than promote host/emulated
evidence into a physical claim. Documentation-only changes need link/scope
consistency checks, not unrelated firmware benchmarks.
