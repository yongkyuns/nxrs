# Services and concurrency

When an operation can wait for input, a file, or a device, putting it in the application's main loop can delay everything else. A worker lets that operation make progress independently, with a bounded inbox to define how much queued work it can accept. Synchronous operations can stay with their caller.

An event-driven worker is an optional design pattern for independent progress. NXRS provides bounded messaging as a reusable crate, and applications can also use ordinary Rust functions, objects or threads. Start with one owner for the state and add a worker where independent progress matters. The example below follows one command from admission through handling and shows how to join the worker at shutdown.

Extend [your first application](getting-started.md#create-a-source-project) with a worker and a bounded channel. To run it in QEMU, complete [Building for NuttX](firmware.md) first. Look up existing service and messaging contracts in the [Rust API reference](../api.md).

## Start with ownership

Keep mutable state with the code that updates it. When a component needs independent execution and accepts events from other components, a worker with a bounded inbox provides one way to own and process them. The application constructs the components, connects them, and controls startup and shutdown.

The camera and Wi-Fi HALs own their device lifecycle and can be polled from the app. A HAL can also own a worker for device readiness and blocking reads. Extract a service when reusable policy or a protocol has an independent contract. A parser or calculation can stay an ordinary function.

| Requirement | Start with |
| --- | --- |
| Transform a value without waiting | A function or an owned synchronous object |
| Share reusable stateful behavior with one caller | An object with `&mut self` methods |
| Isolate blocking I/O or independent timing | An owner with a worker and explicit shutdown |
| Deliver several event types to that owner | A private event enum and narrow public endpoints |
| Reserve capacity for control or faults | Independently bounded admission classes and one logical wait |

<figure class="architecture-art">
  <img src="../../docs/assets/nxrs-owner-event-loop.svg" alt="Producers submit typed events to a bounded inbox. One owner waits, handles one event with private state, and returns to the same wait." loading="lazy">
  <figcaption>A simple owner has one inbox. More demanding admission policies can use several bounded queues while retaining one logical selection point. <a href="../../docs/assets/nxrs-owner-event-loop.svg">Open SVG</a>.</figcaption>
</figure>

## A small event loop

The [worker example](../examples/basic-firmware/examples/worker.rs) owns a counter. It accepts `Add` and `Stop` events through a bounded inbox:

```rust
#[derive(Debug)]
enum Event {
    Add(u32),
    Stop,
}

fn process(inbox: std::sync::mpsc::Receiver<Event>) -> u64 {
    let mut total = 0;
    for event in inbox {
        match event {
            Event::Add(value) => total += u64::from(value),
            Event::Stop => break,
        }
    }
    total
}
```

The owner handles one event at a time. Calls within a handler remain synchronous. Cloning a sender allows several producers to submit commands to the same inbox.

## Run the worker in your application

Replace `../hello/src/main.rs` from [Your first application](getting-started.md#create-a-source-project) with this complete program:

<!-- tutorial:worker-source -->
```rust
use std::error::Error;
use std::io;
use std::sync::mpsc;
use std::thread;

#[derive(Debug)]
enum Event {
    Add(u32),
    Stop,
}

fn process(inbox: std::sync::mpsc::Receiver<Event>) -> u64 {
    let mut total = 0;
    for event in inbox {
        match event {
            Event::Add(value) => total += u64::from(value),
            Event::Stop => break,
        }
    }
    total
}

fn main() -> Result<(), Box<dyn Error>> {
    let (sender, inbox) = mpsc::sync_channel(4);
    let worker = thread::Builder::new()
        .name("counter".into())
        .stack_size(32 * 1024)
        .spawn(move || process(inbox))?;

    let delivery = (|| -> Result<(), mpsc::SendError<Event>> {
        for value in [1, 2, 3] {
            sender.send(Event::Add(value))?;
        }
        sender.send(Event::Stop)
    })();

    // Also let the worker finish if sending a command failed.
    drop(sender);
    let total = worker
        .join()
        .map_err(|_| io::Error::other("counter worker panicked"))?;
    delivery?;
    println!("Processed total: {total}");
    Ok(())
}
```

Keep your manifest unchanged. From your application directory, run the program on your computer.

```sh
cargo run
```

You should see `Processed total: 6`. To run the same worker on NuttX, complete the [target setup](firmware.md#prepare-ubuntu) and build it from the same application directory.

```sh
cargo nxrs build --target esp32s3_qemu_mock
```

Start QEMU with the command in [Building for NuttX](firmware.md#boot-qemu). The binary and shell command remain `hello`, but now execute the worker:

```text
nsh> hello
Processed total: 6
nsh> echo $?
0
```

The program sends three values, requests stop, and joins the worker before printing the result. It closes the sender even if delivery fails. The requested worker stack is 32 KiB; measure the stack use before selecting an allocation for a deployed application.

Here, blocking `send` runs in top-level orchestration while the worker keeps consuming. The worker does not synchronously wait for a reply from its caller. This makes the small example's progress dependency easy to inspect. A production owner handling events should not wait indefinitely for another owner's queue to become writable.

The checked-in source has tests for stop and disconnect behavior. Run these from the SDK checkout:

```sh
cargo test --manifest-path website/examples/basic-firmware/Cargo.toml --all-targets
```

The documentation checks ensure this program matches that source. Target CI also compiles it as your application's `src/main.rs` and runs it in NuttX/QEMU.

[Build a controller](controller.md) adds a capability output and an explicit completion ticket to this progression. It also demonstrates shutdown by closing the only sender, so an occupied command inbox does not need another slot for a stop message.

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

The worker example can use one physical inbox because it has one small, finite producer sequence. A long-running owner may need separate capacity for stop, important commands and ordinary data. Reserving those capacities prevents ordinary traffic from consuming the slots needed for control.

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

Long-running I/O also needs a cancellation or timeout path. The application should be able to finish shutdown without waiting indefinitely for another device or network peer.

For the introductory worker, a `Stop` event is sufficient because the producer can wait and the worker keeps draining. For a long-running hardware owner, use a stop path whose admission cannot be exhausted by ordinary data. Keep terminal failures observable even if their notification could not be queued.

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

<span id="designing-an-application-designing-an-application"></span>
<span id="designing-an-application-3-keep-physical-selection-in-configuration"></span>

## Designing an application

Apply the worker pattern to a controller that controls an output, records events and reports status. Use independent execution only when the required timing or I/O demands it.

<span id="designing-an-application-1-describe-the-behavior-before-the-components"></span>

### Describe the behavior before the components

Write down the decisions a caller needs to understand:

| Operation | Define before implementation |
| --- | --- |
| Set an output | Valid values, allowed transitions and the required acknowledgement |
| Read status | Which owner supplies the state and how freshness is represented |
| Record an event | Whether acceptance or durable commitment is required before continuing |
| Send status | Whether old status can be replaced after a disconnect |
| Stop | Which work drains, which work cancels, and the completion condition |

A command that changes an output and a periodically refreshed status display do not need the same delivery contract. Make that difference explicit at their interfaces.

<span id="designing-an-application-2-choose-owners-around-state-and-waiting"></span>

### Choose owners around state and waiting

Start with one controller object that owns the product state. Its validation, state transitions and record formatting can be ordinary synchronous methods. The top-level application can own that object directly.

Introduce independent execution only where it solves a concrete problem. If storage can block longer than the controller permits, give storage its own worker. If the connection protocol must keep progressing independently, give that behavior an owner too. A simple output control can remain a synchronous capability call.

| Owner or component | Owns | Communicates through |
| --- | --- | --- |
| Application | Composition and startup/shutdown order | Direct construction and lifecycle calls |
| Controller | Product state and command decisions | Typed commands and results |
| Output capability | The selected resource and its control operations | Synchronous capability contract |
| Recorder, if needed | File, pending records and commit policy | Bounded requests plus completion/failure |
| Connection owner, if needed | Socket, protocol and retry state | Bounded reports and connection status |

This table is a proposed partition, not five required threads. Move state into its execution owner. Share an `Arc` or mutex only when a real shared-ownership requirement remains.

<span id="designing-an-application-4-follow-a-command-to-completion"></span>

### Follow a command to completion

Trace one operation through the design before adding background traffic:

1. The input boundary parses and validates the request's shape.
2. The controller accepts or rejects the request according to state and available capacity.
3. The controller applies the requested transition through its output contract and handles the result.
4. If recording is required, it submits the resulting event and observes the level of completion the product promises.
5. It replies with the defined command result. The input boundary presents or encodes that result for its caller.

Do not reply “recorded” after only queueing the record if the protocol promises commitment. If a peer can retry after losing a response, decide whether the operation is idempotent or needs a bounded duplicate-detection scheme. Those decisions belong to the application's protocol.

<span id="designing-an-application-5-give-each-boundary-a-budget"></span>

### Give each boundary a budget

For every queued operation, record capacity, maximum payload size, producer burst, permitted blocking and full-queue behavior. Count payload buffers as well as queue slots. A fixed number of messages containing growable vectors is not a fixed payload-memory limit.

| Boundary | A possible policy | Evidence to collect |
| --- | --- | --- |
| Incoming commands | Reject when full, returning a useful error | Saturation leaves state consistent and does not create a retry backlog |
| Recorder | Stop admission or report a fault when required recording cannot progress | Accepted records have the documented commit/failure result |
| Status output | Replace an obsolete pending value if the protocol permits it | Freshness and replacement remain observable |
| Stop | Reserve an independent path from ordinary traffic | Full and empty data queues both permit shutdown progress |

These are examples of policies to choose, not NXRS defaults for every service. The [services guide](services.md#choose-delivery-behavior) explains admission classes. The [performance guide](performance.md) covers measurement of stacks, queues and payload storage.

<span id="designing-an-application-6-make-startup-and-shutdown-explicit"></span>

### Make startup and shutdown explicit

Create queues and install destination endpoints before starting producers. Acquire required resources before reporting the application ready. Track each successful start so a later failure can unwind only the owners that exist.

<figure class="architecture-art">
  <img src="../../docs/assets/nxrs-owner-lifecycle.svg" alt="Start and acquire resources, admit work while active, close admission and wake waits on stop, join workers, then release resources. Failed cleanup keeps ownership." loading="lazy">
  <figcaption>The application coordinates owners. Only successfully started owners require cleanup, and a failed cleanup must leave ownership and failure visible. <a href="../../docs/assets/nxrs-owner-lifecycle.svg">Open SVG</a>.</figcaption>
</figure>

During shutdown, stop admitting new work, request producer cancellation and wake blocked waits. Finish or cancel admitted work according to its contract. Join workers after their progress dependencies are resolved, then release their resources.

Attempt cleanup for all independent owners even if one operation fails. A convenient `?` in a teardown sequence can otherwise skip later cleanup. Retain errors and any still-live ownership so the caller can decide whether to retry, enter a degraded state or reset the system.

`Drop` behavior is contract-specific. A standard thread handle detaches when dropped; some NXRS resources only request cancellation in `Drop`. Use the explicit stop, flush or join operation when the application needs completion. See [Interfaces and APIs](overview.md#interfaces-and-apis-read-completion-and-lifecycle-semantics).

<span id="designing-an-application-7-test-each-decision-at-its-boundary"></span>

### Test each decision at its boundary

Start with deterministic tests for the controller's synchronous behavior: valid and invalid commands, repeated requests and state transitions. Inject a fake output or sink where the contract allows it. This separates the product decision from hardware availability.

Then exercise ownership and integration: saturate queues, disconnect a receiver, fail acquisition after another owner starts, stall I/O during shutdown, and attempt a fresh start after cleanup. A test should assert the promised state, result and cleanup rather than only checking that a log line appeared.

Finally, build and run the selected target. Verify native resource access, scheduling, stack use and deadlines on the configuration that will run the application. The [testing guide](testing.md) explains the differences between host, target ABI, emulated and physical evidence.

<span id="designing-an-application-turn-the-design-into-code"></span>

### Turn the design into code

Use these existing programs and contracts as small building blocks:

| Next step | Runnable or maintained source |
| --- | --- |
| Start a source project and run it | [Your first application](getting-started.md#create-a-source-project) |
| Follow commands from admission through output and joined shutdown | [Build a controller](controller.md) |
| Add a worker, bounded messages and explicit join | [Services and concurrency](services.md#run-the-worker-in-your-application) |
| Practice ownership, deadlines and synchronization | [Standard-library APIs](standard-library.md) |
| Check actual file and socket behavior | [Networking and storage](standard-library.md#networking-and-storage) |
| Explore a larger application after the fundamentals | [Examples](examples.md) |

Keep the application as an ordinary Rust package. Extract a reusable service when another caller benefits from its behavior and contract, and add platform integration when the required resource needs it.
