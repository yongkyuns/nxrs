# Concurrency and event communication architecture

> **Status:** the acquisition/ownership principles are requirements. Platform
> implementations still require target ABI and physical qualification; channel
> allocation, timing and footprint claims require measurements.

A device can produce work while the application is busy elsewhere. The design
needs to say who owns that work, how much can wait, and how the source stops
before its resources are released. This reference follows those decisions from
the interrupt and acquisition paths to a worker’s inbox and shutdown. The
[service guide](../website/guide/services.md) starts with a runnable worker.

## Architectural decisions

Keep tightly coupled application processing together. Messages cross meaningful
ownership boundaries, not every processing stage. Normalized hardware delivery
is a legitimate asynchronous boundary even when measurements are periodic.

| Concern | Direction |
| --- | --- |
| Service state | Ordinary owning Rust structs with synchronous helper modules |
| Independent execution | Qualified `std` threads; no mandatory actor trait |
| Device acquisition, waiting, parsing and normalization | HAL/provider, never the service event loop |
| Important traffic | Dedicated bounded queue capacity, independent of ordinary measurements |
| Multiple queues | One receiver owner and one logical blocking selection point |
| Multi-queue implementation | Pinned Crossbeam bounded channels as the preferred qualification candidate |
| Simple single-queue cases | Existing std bounded channels remain valid; no automatic migration |
| Latest observations | Fixed exclusive publishers/readers; explicit coalescing, freshness and retained faults |
| Ordered capture | Preserve shared admission, overflow identity and drain/close semantics before changing storage |
| Data inside an owner | Direct calls and borrows |
| Nested shared task locks | Optional std-backed `shared/lock-order` with a declared strict rank order |
| Bulk data across a justified boundary | Explicit bounded buffers/rings with a tested notification contract |
| Acceptance | Functionality, allocations, latency, linked binary size and RAM all matter |

This is an in-process Rust application model. Neither availability of `std` nor
an upstream crate's desktop support qualifies a NuttX or browser target.

Wait for readiness or a deadline. An operation that cannot wait returns a
typed result so its owner can arrange the next attempt. Busy-waiting for a
device, interrupt or peer task is prohibited. A retry on observed atomic
contention must make progress independently of any paused peer, and its
target-specific cost must fit the caller's execution budget.

The [Wi-Fi scan owner contract](../tests/nuttx-std/wifi/CONCURRENCY.md) applies
these rules to an existing owner: execution contexts, queue capacities, wait
dependencies, deadline meaning, and shutdown boundaries. It separates source
invariants from the timing and resource limits a product still has to qualify.

The [std channel performance analysis](std-channel-performance.md) connects
these requirements to the bounded inbox implementation and its reported
ESP32-S3 timing and memory observations. It distinguishes many producers sharing
one inbox from selection across independently bounded queues.

## Ownership and the HAL boundary

The service owns application state, processing policy and HAL session lifecycle.
The provider owns device resources and acquisition/parsing state. Owning a GNSS
session does not mean reading a UART on the service thread.

<figure class="architecture-art">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="assets/nxrs-acquisition-boundary-dark.svg">
    <img src="assets/nxrs-acquisition-boundary.svg" alt="HAL acquisition waits, reads, parses and normalizes device data. A typed endpoint admits it to bounded service queues, where one owner selects inputs and runs local processing." loading="lazy">
  </picture>
  <figcaption>For GNSS, the provider owns UART parsing and coherent measurement assembly. Calibration, fusion and health policy run with the receiving service state. <a href="assets/nxrs-acquisition-boundary.svg">Open SVG</a>.</figcaption>
</figure>

GNSS HAL hides NMEA versus UBX, serial framing, checksums, partial input,
receiver-specific configuration/recovery and coherent measurement assembly.
Reusable protocol/parser crates may implement that work behind the HAL facade.
The service receives device-independent data, not raw packets or descriptors.

The capability contract defines units, coordinates, measurement versus arrival
time, validity, optional fields, epochs, sequence/gap reporting and source
lifecycle. Missing receiver data must not be fabricated. Product decisions,
such as entering degraded navigation, remain service policy.

A blocking provider may own a worker thread. Existing driver workers, shared
provider loops or callbacks are also valid. There is no mandatory thread per
device or parser, and no additional service whose only job is relaying HAL data.
Provider-internal device waits and cancellation remain behind HAL/target support.
No std/Crossbeam channel operation is assumed ISR-safe; use a qualified deferred
path before invoking a service delivery endpoint.

Production acquisition is signal-driven: IMU IRQs or explicitly configured
ODR-derived timer wakes, and GNSS UART readiness, wake HAL-owned acquisition.
Services never poll devices on sampling timers. For an unwired IMU, a HAL timer
feeds the same FIFO drain/normalization path as an IRQ. It is only a wake hint;
actual FIFO contents admit samples. Missed ticks coalesce instead of generating
backfilled measurements. A configured IRQ failure never silently selects a timer.
If the IMU driver cannot take a coherent FIFO timestamp snapshot, it leaves the
samples queued. The HAL allows up to three consecutive retries at the delivery
cadence. The wait is cancellable and can retry an acknowledged watermark
without a new edge. A successful drain resets the retry count. Persistent
ambiguity surfaces as a timeout. Hardware overflow and I/O faults still end
the session immediately. Each physical acquisition owner bounds the absence of
useful source progress through its existing wait. An IMU refreshes this deadline
on actual samples and GNSS on new navigation epochs, including no-fix reports.
Allow scheduling jitter and transient empty or invalid input within the
cadence-derived window. Check pending readiness before declaring a timeout;
a spurious asserted IRQ can retry at the existing delivery cadence.
Loss of device progress terminates the stream with a typed fault and follows the
normal cleanup and retained terminal-result contract. No extra monitoring task
or service polling loop is needed. Reading freshness remains independent of retries.
ISR callbacks only use qualified OS notification; parsing, FIFO/UART I/O and
bounded sink admission execute in task context. Queue-full measurements follow
an explicit loss policy with observable counts/sequence gaps; terminal faults
remain available through the session result even if notification is rejected.

Application processing remains ordinary `&mut self` methods. Do not default to
`Arc<Mutex<Service>>`; move state to the one execution owner. Thread creation
requires the appropriate `Send + 'static` bounds, not that all private state be
`Sync`. Ordinary `main()` remains the composition root. [Thread builder][thread]

## Interrupt ownership on SMP

An interrupt registration is a resource owned by the native driver. Record
the source, allocating CPU, native handle and callback lifetime together when
registration succeeds. Use the CPU returned by the allocator when its handle
exposes one. Publish the route and initialize the callback context before
enabling the source. Carry the same registration through disable,
synchronization and release. A task using a device may move between cores while
the interrupt route stays on its owner.

Use a kernel or SDK operation that can operate on the recorded owner from
task context. Where the API requires execution on that CPU, use an existing
qualified pinned owner or the OS cross-core call. Scope affinity to the
operation that requires it and verify the actual executing CPU before
allocating the route. Set a required worker affinity before the worker can
run or register its callback. A pinned thread is useful when a driver
already needs an independent execution owner or must service an explicitly
CPU-local operation. The interrupt itself runs in interrupt context and can
wake the existing task that owns parsing or I/O.

Treat shutdown as a lifetime barrier. Stop new device events, mask or
acknowledge the source as required by the peripheral, and synchronize with
in-flight callbacks. Complete release on the owning CPU before reusing
callback state, a descriptor or DMA storage. A failed release retains the
registration and its storage for recovery. Check cross-core call lock order
against the ISR and the destination worker. The caller must leave the
destination able to complete the operation. Local interrupt masking and task
pinning each leave the peer CPU running. Use the target's SMP exclusion and
memory ordering for shared state.

The ESP32-S3 tracker UART exercises this contract with forced cross-core
open, close and reopen. The same test pattern applies to other IRQ-owning
drivers when their resource lifetime can cross CPU boundaries. Exercise
both directions, a pending event during close, failed attach or release
where injectable, and a clean restart. Check for stale callbacks, IRQ-slot
leaks and bounded worker progress. QEMU can force the ownership transitions.
Measure actual interrupt and wake latency under BLE, Wi-Fi and display load
on the device. See [NuttX device readiness](nuttx-device-access.md#9-readiness-and-event-delivery)
and [ESP32-S3 interrupt allocation](https://docs.espressif.com/projects/esp-idf/en/latest/esp32s3/api-reference/system/intr_alloc.html).

## Typed endpoints without a global event graph

Services expose command/semantic-event enums. HAL capabilities expose normalized
data/status enums. A destination combines only the types it consumes, potentially
in separate enums for separate admission classes. There is no global message enum,
`Any` registry, subscription system or serialized internal wire format.

Inject a narrow source-typed sink into each producer. Application/service wiring
maps, for example, a GNSS solution to the ordinary queue and a terminal provider
fault to an important queue. The producer need not know the destination's private
enums. Classification is explicit policy, not an arbitrary priority number
supplied by every sender.

The sink runs on the producer and only maps/admit events. It never calls the
receiving service's handler, starts a forwarding thread, or adds an intermediate
HAL-output queue. Rejected events remain owned by the caller. Admission means
queued, not processed, acknowledged or durably stored. [Channel operations][cb]

`shared/messaging` owns generic delivery results and the bounded `Sender<T>` /
`Inbox<T>`. It has no HAL/service dependencies. Its default `channels`
capability supplies a preallocated positive-capacity FIFO and std
synchronization; HAL contracts disable that capability for core-only builds. Producers accept ordinary `FnMut(T) -> DeliveryResult<T>`
callbacks; no sink trait or forwarding worker is needed. Multi-instance identity
uses local variants or bounded tags when needed. Explicit fan-out needs a partial-admission policy; a
sender clone is not a broadcast subscription.

The inbox reserves payload slots at creation and initializes its mutex and
condition variables before publishing endpoints. The state lock protects only
FIFO movement, participant counts and wait predicates. Blocked senders release
the lock while waiting for space; nonblocking admission never waits for space.
Notification and destruction of rejected or undelivered payloads occur outside
the lock. On fixed-priority targets, qualify mutex contention and priority
inheritance under the actual execution policy. The inbox is task-context only.

Use this positive-capacity path for ordered event traffic. Prefer an existing
owner's retained state with a wake for one-time startup results, completions
that have one outstanding slot, and state-change hints. Introduce an additional
FIFO only when consumers require the order of distinct admitted events.

Matched builds of the compact inbox and retained startup results reduced
Motion Tracker's coexistence linked flash from 879,803 to 859,435 bytes
and Home Cam's WROOM linked flash from 1,799,613 to 1,789,821 bytes.
The [tracker SIL](../tests/nuttx-std/tracker-sim/README.md) passed full-rate
two-IMU export, three PPP/TLS reconnects, the recorded GNSS outage and
joined heap reclamation. The [Home Cam host fixture](../tests/tls/product.rs)
sustained about 10 JPEG frames per second with a synthetic detector, ordered
frame delivery, and a stable live allocation histogram across five reconnects.
The tracker SIL uses one active NuttX core. Home Cam's host fixture tests
ordinary Rust synchronization and TLS, with a separate two-core WROOM firmware
build for linked footprint. Physical SMP timing and WROOM stack watermarks
require device measurements.

### Requests that leave the owner responsive

While external work is pending, its requesting owner must continue handling its
other permitted inputs. Retain the operation state and receive completion through
the existing dispatch/wake path. A synchronous reply-channel wait inside a
handler introduces a second wait dependency even if the destination itself has
one well-structured event loop. Blocking sends, worker joins and destructors that
join need the same review.

The [navigation demonstration](event-driven-demo.md#control-without-suspending-observation)
uses an optional stream control with one retained completion per sensor,
allocated during setup. Commands update the stream gate directly through a
nonblocking lock attempt. A contended sample is rejected and counted.
Completion is retained before notification, so a missed wake cannot lose it.
Consuming the reply releases the outstanding slot. The controlled stream adds
no worker or request channel. Blocking convenience calls remain available
for callers with a suitable execution context.

Keep callback behavior bounded and in its declared context. A producer callback
may publish owned data or a wake hint; it must not call the recipient's mutable
handler. Source/API checks prevent particular misuse, but do not prove that
arbitrary Rust, dependency or foreign code cannot block. Qualify the complete
admission, publication and native wake path on the selected scheduler/backend.
This follows the event-loop discipline described by
[Cummings, Managing Concurrency in Complex Embedded Systems](https://www.state-machine.com/doc/Cummings1006.pdf).

### Notification and retention

Specify what a wakeup tells the reader and what remains available to read. The distinction applies at different layers, from driver buffers to application middleware.

| Example | Contract to examine |
| --- | --- |
| NuttX buffered sensor driver | Interrupt or polling acquisition pushes records into the driver's upper-half ring buffer. The reader retrieves buffered events through the device interface. [NuttX sensor drivers](https://nuttx.apache.org/docs/latest/os/drivers/special/sensors/sensors_uorb.html#programming-modes) |
| Zephyr zbus | A subscriber receives a channel reference and reads its current value. A message subscriber receives a copy, while an inline listener runs in the publisher's context. [Zephyr zbus observers](https://docs.zephyrproject.org/latest/services/zbus/index.html#concepts) |
| PX4 uORB | A topic in the flight stack retains one message by default. Configured deeper queues retain more history, and a slow subscriber can still lose messages. [PX4 uORB buffer length](https://docs.px4.io/main/en/middleware/uorb#uorb-buffer-length-orb_queue_length) |

For NXRS, decide per consumer whether it needs current state or ordered history. If one wake can cover several retained records, define how a bounded drain will resume while unread records remain. Check freshness for latest-state readers and use sequence numbers or explicit loss reports for readers that need history.

### Motion Tracker observations and capture

Motion Tracker uses two delivery contracts:

- **Latest observations.** Each independent reader receives complete `Copy` values through its own preallocated triple buffer. Intermediate values can coalesce. Faults are sticky for the acquisition lifetime, and freshness uses the original acquisition timestamp. Notifications are wake hints; readers check retained status.
- **Ordered export.** Each source owns a publisher into a shared, bounded scalar pool. The single consumer retains it across joined communications-worker reuse. Records keep FIFO order within a source. Cross-source order is represented by timestamps and source identifiers. Admission reserves a slot and epoch atomically; retirement waits for admitted publication obligations as well as queued records. Overflow retains the first missing key until accepted records drain. Partial transport writes retain a fixed encoded frame; slots are returned before encoding and I/O.

The [navigation capture policy](../service/navigation/src/telemetry/export/policy.rs) checks the product workload and setup allocation before acquisition starts. The Motion Tracker configuration budgets a shared pool for the resolved IMU rates, receiver workload and burst allowance. No capture queue or transport policy belongs in the HAL. Termination and reconnect must respect epoch retirement. The pool relies on target-qualified atomics; its contention retries have no universal per-call SMP bound.

See [Motion Tracker runtime](../app/motion-tracker/README.md), the [navigation API](../service/navigation/README.md), [owner qualification](../tests/owner-qualification/README.md) and [capture comparison](../tests/mpsc-comparison/README.md) for current budgets, tests and supported timing claims.

[Original measurements and test details](https://github.com/yongkyuns/nxrs/blob/27043c54e2ef9cc38ffc76109df01768967257d8/docs/concurrency-event-communication.md#motion-tracker-observations-and-capture).

## Dedicated capacity, one logical wait point

The baseline for a service needing importance isolation is independently bounded
important and ordinary queues. A dedicated lifecycle-stop queue can additionally
isolate shutdown from an important-event burst. This replaces the earlier rule
of one physical queue for every source.

<figure class="architecture-art architecture-art--compact">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="assets/nxrs-priority-inboxes-dark.svg">
    <img src="assets/nxrs-priority-inboxes.svg" alt="A reserved stop queue, an important queue for critical commands and terminal faults, and an ordinary queue for HAL data and peer events feed one selection point and one owner." loading="lazy">
  </picture>
  <figcaption>Separate capacity isolates admission classes. Selection preference does not preempt a handler or establish fairness by itself. <a href="assets/nxrs-priority-inboxes.svg">Open SVG</a>.</figcaption>
</figure>

All senders for a class fan into its queue. Separate capacity is not a reason to
create one queue per producer, device, enum variant or processing module.

Use existing Crossbeam selection instead of writing a selector. Fixed-arm
`select_biased!` gives the earliest ready arm preference. It does not preempt a
running handler, make arbitrary source order deterministic, or guarantee normal
traffic progress during an unbounded important-event stream. [Biased selection][biased]

Illustrative dispatch shape (not the final helper API):

~~~rust,ignore
loop {
    // Check absolute deadlines between dispatches, not only after a timeout.
    service.run_due_work();
    let remaining = service.time_until_next_deadline();
    crossbeam_channel::select_biased! {
        recv(stop_rx) -> request => { handle_stop_request(request); break; },
        recv(important_rx) -> event => handle_important_or_closed(event),
        recv(ordinary_rx) -> event => handle_ordinary_or_closed(event),
        default(remaining) => {},
    }
}
~~~

There is one blocking selection, not sequential blocking receives. Required
channel closure causes explicit failure/teardown; optional closed channels are
disabled. Disconnected channels are ready, so ignoring errors can spin.
A source can fail while other senders keep its class queue alive; source status
must be explicit rather than inferred from whole-channel disconnection. [Selection][select]

Handlers perform bounded work and do not block waiting for another service,
queue capacity, a device response or a worker join. Service-specific deadline and
fairness policies must be tested under sustained traffic. Strict priority is
acceptable only with a justified important-traffic bound or an explicit starvation
policy. Selection preference is not a real-time scheduling guarantee.

Simple services with only one queue may use `recv`/`recv_timeout`. Existing
standard receivers cannot be passed to Crossbeam's selector. Neither path
requires Rust async. There is no generic service-side descriptor reactor.

## Admission and lifecycle contracts

Independent queues prevent ordinary traffic consuming important-event slots;
they do not make a finite important queue incapable of overflowing.

- Ordinary admission returns accepted, full-with-original-event or closed-with-
  original-event. No implicit allocation, unbounded retry or silent discard.
- Each measurement consumer declares its loss/coalescing policy. A display's
  latest-value semantics must not silently become an estimator's loss policy.
- Important full/disconnected outcomes must be retained/retried or escalated by a
  bounded source-specific protocol. Terminal state must remain observable even
  when its event cannot be admitted; do not report overflow only by sending
  another event into an already full queue.
- Shutdown has isolated admission. The initial fixture uses a capacity-one,
  lifecycle-owner-only stop queue. A pending duplicate stop may be treated as
  already requested; normal traffic can never occupy that slot. Disconnect and
  completion remain distinct from successful admission.

Source rates, burst bounds, capacities, permitted retry storage and overflow
visibility are part of the resource contract. HAL acquisition must not block
indefinitely on the consumer and become unable to drain hardware or cancel.

Assign task priorities using service deadlines and dependencies. A sensor
drain should preempt bulk export and rendering when the device buffer requires
it. Include the driver work that makes the acquisition task runnable. For
example, GNSS UART service follows receive-buffer headroom at the configured
baud rate. The fix cadence only describes when fixes are published. Verify
effective priorities and measure worker wake latency and sample loss with slow
or stalled consumers.

Lifecycle meanings are separate:

| Milestone | Meaning |
| --- | --- |
| Start accepted | Session exists and initialization has begun |
| Ready | Provider configured and capable of acquisition; not necessarily a valid GNSS fix |
| Operation accepted | Request admitted; later completion is explicit where needed |
| Stop requested | Cancellation initiated without blocking normal service dispatch |
| Acquisition stopped | Native acquisition has ended; apply the capability's callback-retirement contract |
| Callbacks quiescent | No remaining callback or sink invocation can access its captured resources |
| Joined | Worker execution has terminated and its resources are reclaimed |

Create queues and install sinks before enabling production. Roll back partial
starts. Provider stop must wake a blocked device wait. Quiescence does not remove
already queued events: the session contract defines draining/discard and, when
restart is supported, how old-session data is rejected.

For Wi-Fi, `ProviderStatus::Stopped` records successful native cleanup before
the final status sink runs. Retain sink-owned resources until successful
`Wifi::finish()` establishes callback retirement and worker joining. Publishing
the terminal snapshot before its wake preserves reconciliation when the final
event is rejected. Status observation alone is not permission to reclaim the
sink. The worker releases its pending-state mutex before external wake and final
notification calls.

Do not join a producer that still needs the joining service to drain a full
queue. The single-wait rule applies to normal dispatch; explicit joins belong to
teardown after progress dependencies are resolved. Do not hide a blocking join
in `Drop`. A retained HAL session whose worker retains a sender cannot rely on
automatic inbox closure to start shutdown. [Join semantics][join]

## Compile-time ordering for shared locks

Keep state with its execution owner when possible. When an operation must hold
several shared task-context mutexes, `shared/lock-order` provides an optional,
dependency-free `nxrs-lock-order` crate, imported as `lock_order`. It wraps the
ordinary std mutex; it does not add a thread, queue, executor or async API.
Existing locks are not automatically migrated or covered by its checks.

Declare one consistent acquisition order with type aliases. `Next<Unlocked>`
is the first rank, `Next<State>` is the next rank, and further ranks follow the
same pattern. The relation is strict and transitive: callers may skip ranks,
but cannot acquire an equal or lower rank while holding a higher one. Two
different mutex values at the same rank cannot be held together. Rank aliases
describe positions in this order, not independently extensible lock classes;
downstream code cannot implement additional ranks or ordering edges.

```rust
use lock_order::{scope, Mutex, Next, Unlocked};

type State = Next<Unlocked>;
type Statistics = Next<State>;

let state = Mutex::<_, State>::new(Vec::<u32>::new());
let statistics = Mutex::<_, Statistics>::new(0_u32);
scope(|root| {
    state.with_lock(root, |held, samples| {
        samples.push(42);
        statistics.with_lock(held, |_, count| *count += 1)
    })
})
.expect("one root scope per thread")
.expect("state is not poisoned")
.expect("statistics are not poisoned");
```

Pass the current `&mut LockContext<Level>` to every helper that acquires these
locks. Helpers can use `Level: Before<RequiredRank>` instead of naming every
caller rank. Each acquisition exclusively borrows its parent context for the
entire call, so a closure cannot bypass its current rank by reusing an earlier
context. The native guard stays private inside `with_lock`; only borrowed data
and a borrowed higher-rank context reach the closure. Their lifetimes prevent
them from escaping, including through a returned future. There is no public
guard to retain with `mem::forget` and no unranked native-mutex accessor.
Exclusive ownership still permits `get_mut` and `into_inner` without locking.

Start `scope` at an ordinary thread entry or at the outer boundary of a bounded
synchronous operation, then pass its context through the call tree. Contexts
cannot be constructed, cloned, sent or shared across threads. Each thread has
an independent root. A nested call to `scope`, including one from a callback,
returns `ScopeError::AlreadyActive` before invoking its closure. This small
thread-local runtime check closes the fresh-root bypass; root uniqueness is
not a compile-time claim. Its flag clears on normal return and unwinding.
Poisoned mutexes return `Poisoned` without running the data closure or silently
recovering state. Exclusive owners can explicitly inspect std's poison result
through `get_mut` or `into_inner`.

The compile-time contract excludes lock-order cycles among acquisitions made
through this API. It does not establish global deadlock freedom: channel waits,
joins, callbacks waiting for other threads, unmanaged locks and foreign code
can still form cycles. Do not hold these locks across rendering, device I/O,
queue waits or worker joins. Acquisition remains std's blocking operation;
fairness, bounded waiting, ISR safety and timing are separate qualification
work. Priority inheritance comes from the target's normal std backend and
[NuttX configuration policy](build-system.md). It limits one scheduling source
of inversion; it does not replace lock ordering or prove a deadline.

Run `cargo test --locked -p nxrs-lock-order` for real downstream `cargo check`
controls covering reversed/equal ranks, reacquisition, parent-context reuse,
escaping borrows, thread transfer, forged ranks/contexts and native access.
The same command checks valid nested/helper calls, independent ordinary
threads, callback reentry, poisoning and unwind cleanup, and compiles the
example above. The crate is host-checked with Rust 1.90 and the pinned NuttX
nightly. Target TLS initialization, native mutex initialization, allocations
and linked footprint still require qualification before production adoption.

## Memory budgets for deadline-sensitive work

Reserve bounded scratch, queue and buffer storage during construction or session
setup. The owning component supplies and reuses it through the normal API.
Keep capacity and exhaustion behavior explicit. Reject excess work or apply
bounded backpressure using the capability's existing policy.

On fixed-priority targets, qualify steady-state code for zero calls to the
shared heap, including frees, first-use work, error paths and native SDK calls.
Measure setup, reconfiguration and teardown separately. Exercise the full
supported inputs when adding a reserve. Use priority inheritance for shared
task-context locks where supported and qualify the resulting wait times.

Apply the [embedded execution requirements](architecture.md#embedded-execution-requirements)
to failure handling too. Construct and retain concrete fault values without
avoidable formatting or boxing allocations; preserve causes already owned by
the failing operation. Formatting, logging and destroying an arbitrary cause
remain separate operations whose heap, lock and timing behavior needs evidence.
A bounded text buffer does not bound argument evaluation, a user formatter,
lazy thread-local setup, or the output sink. Capacity errors must have explicit
nonpanicking handling.

Normal task logging is not qualified for panic, OOM or ISR use merely because
its encoder does not allocate. Examine the pinned panic implementation and
effective [build policy](build-system.md#native-qualification-settings):
abort-after-reporting and immediate abort have different dependencies. For fault
qualification, exercise first and repeated failures and cleanup independently;
include allocator, lock and output failure where those resources are in scope.
Keep constructor-level allocation checks distinct from end-to-end recovery,
stack high-water and worst-case latency measurements.

The CoreS3 tracker selects native RAM syslog for ordinary diagnostics. Each
logging caller formats text and writes to the native ring on its own task. The
app's existing communications owner services typed sensor export before admitting
at most one 96-byte log chunk per 100 ms. It encodes the raw bytes in a bounded
Protobuf frame (at most 113 bytes with framing) or legacy JSON frame and reuses
the existing summary/diagnostic publication slot. Once a log frame is admitted,
partial writes preserve its bytes until completion or stream retirement.

The native ring has a 4,096-byte payload and overwrites old bytes without
backpressure on producers. Native critical sections protect the bounded write
and read copy; reader setup allocates separately. Preserve the
[product's byte-loss and lifecycle contract](../app/motion-tracker/README.md#system-logs-through-telemetry),
[shared transport ownership](architecture.md#sensor-and-diagnostic-telemetry)
and measure physical radio contention before changing the admission budget.

Use positive-capacity bounded channels with a fixed set of participants and
selection arms. Do not create channels/selectors/threads during normal dispatch.
Prefer fixed-arm macros to constructing a dynamic `Select` repeatedly.

Neither `std::sync::mpsc::sync_channel` nor Crossbeam's bounded API promises an
allocation-free lifecycle. Allocation behavior depends on the selected source:
the [generic std implementation][std-implementation] and
[Crossbeam][cb-source] have their own blocking bookkeeping, while nxrs's pinned
NuttX SDK uses the [bounded queue/waiter backend](std-channel-performance.md#where-the-memory-goes)
described in the performance analysis. That backend preallocates the ring and
keeps blocked-operation waiters on caller stacks. Thread/parker setup and
payload-owned buffers still need accounting. Fixed message storage does not
prove allocation-free waiting; reusable first-use bookkeeping is also different
from allocation per message. Audit the pinned sources and measure the complete
path.

Record construction, first blocking use, repeated ready-path operations,
repeated blocking/timeouts, overload and teardown separately. First-blocking
cases run on fresh threads/processes so earlier tests cannot hide lazy setup.
Initialization and every participant's prescribed first-use setup must be
explicit. Target acceptance is documented bounded initialization and no
unbudgeted steady-state allocator activity; measured exceptions must be reported,
not normalized away by calling arbitrary extra warm-up iterations.

Reuse `tests/allocation-probe`. Rust allocator hooks do not account for all
libc/OS heap usage or task stacks, and instrumented timings are not performance
measurements. Keep allocation, timing and linked-footprint artifacts separate.
Crossbeam is preferred for its required selection functionality, not yet claimed
qualified or superior on a particular target. Do not write a replacement mailbox
unless qualification identifies a concrete unmet requirement.

## Binary footprint is a first-class acceptance criterion

Measure the final linked executable/firmware, not `.rlib` sizes or the sum of
crate archives. Adding a dependency and using a dependency are different cases;
dead-code elimination, LTO, panic handling and shared runtime paths affect the
marginal linked cost. [Cargo profiles][profiles]

Required comparison ladder:

| Variant | Purpose |
| --- | --- |
| Minimal C with matched kernel configuration | Existing OS/application baseline |
| Minimal Rust core/no_std with comparable entry, where buildable | Separates Rust core/entry from std startup effects |
| Minimal ordinary Rust std | Whole-image incremental std/entry/runtime cost |
| Std plus one thread/join workload | Incremental threading use |
| Std bounded channel workload | Standard-channel baseline |
| Crossbeam bounded channel with the same workload | Dependency substitution delta, not a different workload |
| Crossbeam separate queues plus selection | Incremental selection/queue-isolation cost |
| Std channel and Crossbeam used together | Measures coexistence/possible duplicated implementations during migration |
| Future thin nxrs helper with the same workload | Measures framework overhead after extraction, not before it exists |

Use the same target, source workload/payload, compiler/SDK and library versions,
resolved NuttX settings, stack configuration, optimization, LTO, panic strategy,
linker/GC options, instrumentation state and enabled features for matched pairs.
Only explicitly enumerated application-selection differences may be ignored in
kernel-config comparisons. Reject mismatches rather than print misleading deltas.

Report bytes and incremental deltas for text/read-only code/data, initialized
data, BSS, `text + data` (flash-like proxy), `data + BSS` (static-RAM proxy), and
actual loadable/flash image size where available. Keep full ELF file size separate
from those metrics: debug/symbol metadata is not device flash. Account separately
for alignment/gaps, stacks, heap peaks and reserved pools. Keep maps/section tables,
symbol evidence, build commands, resolved configs, lockfile/feature identities and
artifact hashes. A Rust no_std baseline must demonstrate absence of std runtime
symbols; a label alone is not evidence.

C versus minimal std is a whole-image deployment delta, not a language-intrinsic
constant. No_std versus std includes their entry/panic choices unless separately
controlled. Host dynamically linked binaries are diagnostics, not MCU flash
estimates. Firmware on the actual target is the adoption gate. Reuse the existing
matched C/std footprint pipeline under `tests/rtos-bench` rather than replace it.

Record dependency features and transitive dependencies. Repeat the relevant
matched rows when adding a runtime dependency; inspect coexistence before claiming
that replacing std channels necessarily reduces size. Size, memory and latency
tradeoffs go into the review, not an unsupported claim of zero-cost abstraction.

## Bulk data remains a separate concern

Keep local samples/frames borrowed within one service. Across a justified
boundary use an explicitly sized pool/ring or preallocated owning buffers.
Moving a `Box<[u8]>` does not deep-copy bytes; immutable `Arc` is for actual
simultaneous readers, not unrestricted mutation. DMA/cache/completion constraints
remain provider responsibilities.

Generic pool/notification machinery is not part of the first shared crate.
Path-specific implementations must test rejected availability notifications,
partial draining, re-notification and stop/restart. Pending data cannot become
permanently invisible after a full inbox rejects its wake event. All notification
handling remains integrated into the service's one selection point.

## Implementation sequence and qualification boundaries

1. Qualify raw std versus pinned Crossbeam with a synthetic HAL producer and
   separate stop/important/ordinary queues; use existing allocation instrumentation.
2. Add matched linked-size variants and comparison guards, then run the selected
   native and NuttX builds. Keep each result tied to exact source/toolchain/config.
3. Extract only repeated endpoint, dispatch and lifecycle machinery into a small
   neutral crate after the fixture passes. No actor runtime, custom queue algorithm,
   serializer, global enum, service graph or service-side device poller.
4. Integrate one event-producing HAL and coarse processing service; qualify provider
   cancellation and data normalization before broader migration.

The [GNSS HAL](../hal/gnss/README.md#event-driven-session) implements bounded event
delivery through `open(sink)` and a session with explicit `request_stop()` and
`join()`. `shared/acquisition` supplies worker lifetimes and readiness; GNSS
owns queue-full handling and terminal notification. The event demo exercises
the topology under portable and stress workloads.
See [architecture.md](architecture.md) and [event-driven-demo.md](event-driven-demo.md).

Tests must cover typed multi-source delivery, isolated capacity, important-full
outcomes, biased selection and non-preemption, deadlines under sustained traffic,
source failure while peers remain alive, full-queue stop, partial-start rollback,
blocked device-read cancellation, callback quiescence, allocation phases and
mismatch-rejecting footprint reports. A fixture's synthetic cancellation is not
qualification of a real UART/driver cancellation implementation.

Crate names, sink-wrapper syntax and concrete GNSS fields are implementation
choices. Target cancellation support, fairness limits and measured resource
budgets are acceptance work. The architecture need not be reopened to choose them.

## References

References describe mechanisms, not nxrs target qualification. Pin dependencies
and toolchains in the executable qualification change.

[thread]: https://doc.rust-lang.org/std/thread/struct.Builder.html
[join]: https://doc.rust-lang.org/std/thread/struct.JoinHandle.html
[cb]: https://docs.rs/crossbeam-channel/0.5.17/crossbeam_channel/
[biased]: https://docs.rs/crossbeam-channel/0.5.17/crossbeam_channel/macro.select_biased.html
[select]: https://docs.rs/crossbeam-channel/0.5.17/crossbeam_channel/macro.select.html
[cb-source]: https://docs.rs/crossbeam-channel/0.5.17/src/crossbeam_channel/lib.rs.html
[std-implementation]: https://doc.rust-lang.org/src/std/sync/mpmc/mod.rs.html
[profiles]: https://doc.rust-lang.org/cargo/reference/profiles.html
