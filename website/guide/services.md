# Services and concurrency

When an operation can wait for input, a file, or a device, putting it in the application's main loop can delay everything else. A worker lets that operation make progress independently, with a bounded inbox to define how much queued work it can accept. Synchronous operations can stay with their caller.

An event-driven worker is an optional design pattern for independent progress. NXRS provides bounded messaging as a reusable crate, and applications can also use ordinary Rust functions, objects or threads. Start with one owner for the state and add a worker where independent progress matters. The following sections explain how independent workers communicate, account for overload, and release resources.

The [worker tutorial](worker.md) exercises the basic pattern using standard Rust. The [Rust API reference](../api.md) describes the optional NXRS messaging and service contracts.

## Start with ownership

Keep mutable state with the code that updates it. When a component needs independent execution and accepts events from other components, a worker with a bounded inbox provides one way to own and process them. The application constructs the components, connects them, and controls startup and shutdown.

The camera and Wi-Fi HALs own their device lifecycle and can be polled from the app. A HAL can also own a worker for device readiness and blocking reads. Extract a service when reusable policy or a protocol has an independent contract. A parser or calculation can stay an ordinary function.

| Requirement | Start with |
| --- | --- |
| Transform a value without waiting | A function or an owned synchronous object |
| Share reusable stateful behavior with one caller | An object with `&mut self` methods |
| Isolate blocking I/O or independent timing | An owner with a worker and explicit shutdown |
| Deliver several event types to that owner | A private event enum and narrow public endpoints |
| Reserve capacity for control or faults | Separate bounded queues with one logical blocking wait |

<figure class="architecture-art">
  <img src="../../docs/assets/nxrs-owner-event-loop.svg" alt="Producers submit typed events to a bounded inbox. One owner waits, handles one event with private state, and returns to the same wait." loading="lazy">
  <figcaption>A simple owner has one inbox. More demanding admission policies can use several bounded queues while retaining one logical selection point. <a href="../../docs/assets/nxrs-owner-event-loop.svg">Open SVG</a>.</figcaption>
</figure>

<span id="a-small-event-loop"></span>
<span id="run-the-worker-in-your-application"></span>

For a runnable example of a standard Rust worker, see [Run a worker with Rust threads](worker.md).

## Choose delivery behavior

A bounded queue needs an explicit full-queue policy. `send` waits for capacity; `try_send` returns the value when the queue is full or disconnected. Choose between backpressure, rejection, or a latest-state representation according to the operation. A command that must be acted on needs different handling from a replaceable status update.

Record errors and rejected work where the application can respond. Avoid an unbounded retry list beside an otherwise bounded inbox. [Event communication](../../docs/concurrency-event-communication.md) describes NXRS delivery and lifecycle conventions in detail.

| Event | A useful contract | Question to answer on saturation |
| --- | --- | --- |
| Command that must run | Admission result, then an explicit completion result | Can the caller wait, retry with a bounded deadline, or receive rejection? |
| Replaceable status | Latest value with freshness information | Which older value can be replaced, and how is staleness detected? |
| Measurement or record | Declared loss, sequence and gap semantics | Is dropping allowed, and how is loss reported? |
| Terminal fault | Retained fault state plus notification | How can the owner read the fault if notification fails? |
| Stop request | Admission independent of ordinary traffic | What wakes the owner when its data inbox is full or empty? |

Cloning a sender gives another producer access to the same destination. When sending to multiple destinations, handle admission separately for each one. If an estimator accepts a sample and a recorder is full, record the gap or retry just the recorder within its budget. Retrying both could make the estimator integrate the sample twice. See [examples of notification and retention contracts](../../docs/concurrency-event-communication.md#notification-and-retention).

## Expose a narrow service interface

Keep an owner's event enum private when callers only need a small set of operations. Public methods such as `submit`, `status` or `stop` can validate inputs and translate them into internal messages. A producer can receive an ordinary typed callback that only admits its event to the destination; the callback must not run the destination's handler inline.

Distinguish these milestones in the API:

| Milestone | Meaning |
| --- | --- |
| Accepted | The destination took responsibility for the request |
| Completed | Its handler finished the defined operation |
| Committed | The stronger external guarantee specified by the operation holds |
| Stopped | New production or callbacks have ceased |
| Joined | Execution has terminated and its resources can be reclaimed |

Use a request/reply channel only where a result is needed. Include an operation deadline and handle disconnection. A synchronous request from one owner to another also creates a progress dependency; two owners must not each block waiting for the other to process a request.

The optional [messaging crate](../../shared/messaging/src/channel.rs) provides `bounded`, a cloneable `Sender`, and a unique `Inbox`. `Inbox::wait(None)` waits for work; `wait(Some(duration))` waits for work or timeout. It wraps standard bounded channels and does not introduce a broker or global registry. Direct use of `std::sync::mpsc` remains appropriate, as the tutorial demonstrates.

## One wait point, with the right capacity boundaries

The [worker tutorial](worker.md) uses one inbox for its finite sequence of commands. A long-running owner may need separate capacity for stop, important commands and ordinary data. Reserving those capacities prevents ordinary traffic from consuming the slots needed for control.

Use one logical blocking selection point for multiple inputs. The [event communication reference](../../docs/concurrency-event-communication.md#dedicated-capacity-one-logical-wait-point) describes the multi-queue selector candidate and its receiver compatibility. A bounded single inbox also provides one wait point when its delivery policy meets the application requirements.

A preferred selection arm does not preempt a handler already running. Bound handler work, check absolute deadlines between dispatches, and define ordinary-traffic progress under sustained important traffic. A closed channel is ready immediately: handle closure or remove an optional closed input instead of repeatedly selecting it.

See [Event communication](../../docs/concurrency-event-communication.md#dedicated-capacity-one-logical-wait-point) for the dispatch model and [Event-path measurements](../../docs/std-channel-performance.md) for measured behavior and supported configurations.

## Bound execution and interference

A real-time deadline spans the point where an operation becomes due until its specified completion. When a sample must complete before its next 10 ms release, bound the full acquisition path. A FIFO-based sensor can have a different deadline for a drained batch. This includes interrupt delivery, thread wake-up, bus transfer, parsing, queue admission and any required downstream processing.

Consider each execution context separately:

- In interrupt context, acknowledge the source and perform bounded, qualified notification. Defer device transactions and typed application messages to task context. Avoid waiting for downstream capacity while handling an interrupt.
- In task context, block on readiness or an explicit deadline. Drain the available work within the owning component's budget. A blocking device transfer may release the CPU, but it can still consume elapsed time and occupy a resource.
- In a consumer, keep the handler's processing cost and lock scope small. A slow file or network operation needs independent progress from deadline-sensitive acquisition when the two cannot share a wait point.

A fixed-priority scheduler gives higher-priority ready work preference. Shared locks and native allocation paths can still introduce blocking. Measure lock wait and hold time, verify the mutex protocol on the target, and reserve storage before entering time-sensitive paths. On multiple cores, include both interrupt and task access to shared state and account for the actual cache and bus behavior.

A larger queue absorbs a burst within its capacity. It also permits more work to wait before processing. Choose the delivery policy and deadline first, then verify the capacity and processing rate under interference. See [the timing and memory method](performance.md#define-the-workload-and-budget) and the [embedded execution requirements](../../docs/architecture.md#embedded-execution-requirements).

## Keep I/O out of unrelated owners

A blocking operation belongs with the component responsible for it. Hardware acquisition produces application events; it does not call arbitrary service handlers from an interrupt. A network or storage worker can own its handles and report completion through typed messages.

[Logging and telemetry](logging-telemetry.md) applies this pattern to structured measurements and system logs. The application connects typed endpoints during setup and the existing communications owner handles delivery.

Use short, bounded interrupt notifications and defer parsing, allocation, and ordinary Rust channel operations to thread context. Keep registered callbacks and buffers alive until their producers have stopped.

## Shut down in order

Stop accepting new work, request producer shutdown, wake blocked waits, and join workers before releasing their resources. Decide whether admitted work is completed or cancelled. Dropping all senders closes a channel; a `Stop` message provides an explicit command while senders still exist.

A standard Rust `JoinHandle` detaches when dropped. Check the owning capability contract for what `Drop` does, and use explicit stop, flush and join operations when the caller needs completion.

Long-running I/O also needs a cancellation or timeout path. The application should be able to finish shutdown without waiting indefinitely for another device or network peer.

For the introductory [worker](worker.md), a `Stop` event is sufficient because the producer can wait and the worker keeps draining. For a long-running hardware owner, use a stop path whose admission cannot be exhausted by ordinary data. Keep terminal failures observable even if their notification could not be queued.

During partial startup, remember which owners actually started and stop those owners if a later acquisition fails. During shutdown, attempt cleanup for every independent resource, retain the errors, and release a resource only after its producer has become quiescent.

A consumer can receive Stop and still deadlock. If it joins a producer blocked on a full data queue, the producer needs that same consumer to free a slot before it can exit.

<figure class="architecture-art architecture-art--compact">
  <img src="../../docs/assets/nxrs-shutdown-wait-cycle.svg" alt="The consumer waits for the producer to exit. The producer waits for a free queue slot. Only the consumer can drain the queue, and it is waiting in join." width="800" height="380" loading="lazy">
  <figcaption>Each arrow points to a condition the preceding step depends on. <a href="../../docs/assets/nxrs-shutdown-wait-cycle.svg">Open the full-size diagram</a>.</figcaption>
</figure>

Give the producer an exit path before joining. It can reject a full-queue send and apply its loss policy, leave a cancellable wait, or finish sending while the consumer drains during shutdown. Test Stop with the destination already full and verify both bounded completion and the disposition of admitted work.

The [application design guide](services.md#designing-an-application) works through startup and shutdown as an application responsibility.

## Scheduling and tests

Test queue saturation, disconnects, partial startup, cancellation, and cleanup as well as normal processing. On fixed-priority targets, check the complete producer/consumer schedule: a nonblocking queue operation may still contend with other participants internally.

Next, [build a controller](controller.md) that uses a worker to switch an output and report the result of each command. For your own tests, use [Testing and debugging](testing.md) and [Performance and memory](performance.md).

<span id="describe-the-behavior-before-the-components"></span>
<span id="choose-owners-around-state-and-waiting"></span>
<span id="follow-a-command-to-completion"></span>
<span id="give-each-boundary-a-budget"></span>
<span id="make-startup-and-shutdown-explicit"></span>
<span id="test-each-decision-at-its-boundary"></span>
<span id="turn-the-design-into-code"></span>

<span id="designing-an-application-1-describe-the-behavior-before-the-components"></span>
<span id="designing-an-application-2-choose-owners-around-state-and-waiting"></span>
<span id="designing-an-application-3-keep-physical-selection-in-configuration"></span>
<span id="designing-an-application-4-follow-a-command-to-completion"></span>
<span id="designing-an-application-5-give-each-boundary-a-budget"></span>
<span id="designing-an-application-6-make-startup-and-shutdown-explicit"></span>
<span id="designing-an-application-7-test-each-decision-at-its-boundary"></span>
<span id="designing-an-application-designing-an-application"></span>
<span id="designing-an-application-turn-the-design-into-code"></span>

## Designing an application

Consider a connected controller that switches an output, records an event and reports status. Its application owns the product state and decides what a successful command means. Validation and state transitions can be synchronous. If recording or communication must continue independently, isolate that work behind a reusable service.

| Owner or component | Owns | Communicates through |
| --- | --- | --- |
| Application | Composition and startup/shutdown order | Direct construction and lifecycle calls |
| Controller | Product state and command decisions | Typed commands and results |
| Output capability | The selected resource and its control operations | Synchronous capability contract |
| Recorder, if needed | File, pending records and commit policy | Bounded requests plus completion/failure |
| Connection owner, if needed | Socket, protocol and retry state | Bounded reports and connection status |

A command result can mean that the output changed, that its event was queued, or that a durable record was committed. Specify the required completion semantics at the public interface. If peers can retry, account for repeated requests. Status updates may be replaceable when the protocol permits it.

Construct the device handles and connect the service endpoints before starting producers. Release them in the reverse dependency order after cancellation and joined shutdown. The preceding sections describe queue capacity, overload and lifecycle constraints. Use the [resource and timing model](performance.md) to size the execution contexts and [Testing and troubleshooting](testing.md) to exercise the expected failures.

[Build a controller](controller.md) walks through a concrete implementation of command handling, an output capability and completion reporting.
