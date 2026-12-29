# Firmware execution design

Load only the relevant sections. The owning architecture and product documents
establish requirements; this reference helps reveal resource costs, progress
dependencies and failure behavior. Preserve ordinary Rust `std` and NXRS's
capability boundaries; bare-metal and other RTOS conventions do not override them.

## Device ownership and transfers

Start with [HAL architecture](../../../../docs/hal-platform-architecture.md),
[NuttX access](../../../../docs/nuttx-device-access.md) and
[static devices](../../../../docs/peripheral-composition.md#static-device-composition).
Trace physical endpoints, buses, IRQs, DMA channels, buffers and sessions through
construction and retirement. Verify clocks, bus mode/rate, register/FIFO semantics,
and effective configuration against the pinned BSP, driver and device documentation.
Keep chip protocol in the driver and acquisition, readiness, normalization and
delivery in the HAL. Do not introduce another forwarding owner or bypass the
native driver for a speculative speedup.

Prefer the simplest qualified transfer. Estimate synchronous I/O, interrupts,
batching and DMA for the actual payload and event rate. DMA setup/completion
can cost more than short transfers. Include competing bus clients, framing,
FIFO headroom and controller completion. Batch only when supported by the
device; preserve timestamps and sample identity. A wake indicates possible
work, not a valid sample.

For DMA, establish accessible memory regions, alignment, cache-line and
coherency constraints, and whether native APIs own cache maintenance. Identify
buffer ownership before submission, during device access, on completion and
on cancel. Publish only after completion and required synchronization; prevent
overlapping CPU writes and DMA access, including shared cache lines. Volatile,
Rust borrows and local IRQ masking do not establish device/SMP coherency.
Synchronize or stop native access before reusing storage. Prove unsafe
boundaries against the actual controller and native implementation; exercise
partial transfer, completion races, errors, cancellation and reopen where relevant.
Follow the [IRQ workflow](../SKILL.md#interrupt-safety-across-threads-and-cores).

## Timing and progress

Use [concurrency](../../../../docs/concurrency-event-communication.md) and
[resource mutex policy](../../../../docs/build-system.md#resource-mutex-policy).
Begin with end-to-end deadlines, release rates, bursts, device buffer headroom
and active work rather than priorities assigned by component name. Include
IRQ/deferred work, arbitration, blocking, wake latency, competing tasks, clocks,
memory/cache and affinity. A GNSS UART may require timely byte draining even
when fixes arrive slowly. Distinguish execution budget and response time.

Prefer direct calls within an owner, existing synchronous helpers and existing
workers. Give each active owner one logical wait point. Justify independent
workers by progress, blocking or isolation needs. Map locks, sends, replies,
callbacks, joins and foreign calls into the same dependency analysis. Inspect
the actual primitive and target backend: `try_*`, lock-free algorithms and
atomics do not prove bounded progress. Spinning on a preempted lower-priority
reservation can prevent the publisher from running. NXRS's normal NuttX
resource mutexes use priority inheritance; it cannot eliminate lock cycles,
long critical sections or queue dependencies. Consider the optional existing
lock-order API when appropriate. Avoid holding locks across device I/O,
rendering or joins. Qualify SMP separately.

## Capacity and semantics

Determine whether each consumer needs newest complete data, ordered history,
request/completion, terminal state or wake hints. Match existing typed endpoints
to those contracts. A latest-value display path must not quietly become a lossy
estimator or capture path. Preserve source identity, freshness, timestamps and
sequence/loss semantics where relevant.

For an empty ordered backlog, a conservative first estimate is burst records
plus the ceiling of arrival rate times maximum consumer stall. Add existing
backlog, outstanding reservations and other sources where applicable; use the
actual shared or per-class admission contract. Check whether sustainable drain
rate exceeds sustained arrivals; otherwise extra storage only delays overload.
Verify burst and sustained traffic, independent important/control capacity,
bounded dispatch, coalescing, and resuming a drain without a new producer event.
A sizing estimate is not a deadline proof. Specify full/closed outcomes,
observable loss and retained terminal state; cancellation must not depend on
spare data capacity.

## Memory and recovery

Read [memory qualification](../../../../docs/memory-qualification.md),
[NuttX heap/stack](../../../../docs/nuttx-memory-qualification.md) and
[buffer placement](../../../../docs/memory-qualification.md#buffer-placement). Budget linked flash,
static RAM by relevant bank, stack reservation/high-water, retained/peak heap,
allocator and queue metadata, native resources, buffers and temporary copies.
Separate setup, first use, steady work, faults, reconfiguration and teardown.
Reserve deadline-sensitive workspace during setup; qualify shared heap activity,
including frees and native calls. Use fallible capacity handling where the
contract permits recovery. A blanket no-heap rule or universal stack size
is not NXRS policy. Avoid constructing large inline temporaries on small
stacks. Use shared storage, pools or zero-copy paths only when ownership,
placement, lifetime, contention and measured costs justify them.

Identify plausible faults from the actual product: invalid config, partial
start, missing data, bus errors, saturation, disconnect, deadline expiry and
failed retirement. Distinguish transient retry, degraded availability, terminal
session failure and product restart. Retry only when it can help, with bounded
attempts/deadline and observable exhaustion. Avoid speculative guards, universal
retries and arbitrary timeouts that hide the cause. Keep useful capabilities
running when the product contract permits; do not mark stale observations valid.
Keep errors typed and retained independently of admission. Publish before
notifying, wake waits on cancellation, quiesce/join before release, and retain
resources that cannot safely be reused after failed retirement.

Use existing diagnostic ownership and the production RAM syslog path where
selected. Formatting, error destruction and panic/OOM/ISR reporting need
separate qualification; bounded text is not bounded execution. For watchdog
or power-policy work, define useful forward progress, actual reset/retention
semantics and measured duty cycle/energy. Do not introduce a watchdog, power
mode or global recovery framework as a default.
