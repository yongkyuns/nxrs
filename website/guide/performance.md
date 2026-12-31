# Performance and memory

Firmware must fit within the target's flash and RAM, sustain its required data rates, and complete time-critical operations within their deadlines. On a microcontroller, the available memory, processor speed and peripheral bandwidth shape application design.

This guide explains how to estimate these costs before selecting hardware or adding features, and how to verify the resulting firmware. It uses a hypothetical data logger that reads a sensor at 100 Hz as a running example. The logger must process each sample within 20 ms of data readiness without losing samples.

<span id="define-the-workload-and-budget"></span>
<span id="existing-evaluations"></span>

## Flash footprint

An NXRS image built for NuttX includes native operating-system code, board support, selected drivers, the Rust runtime and standard-library functions used by the application, and the application itself. CPU architecture, native configuration, compiler optimization and the capabilities you enable all affect linked size.

Three factors determine the size of the linked Rust code.

- **Startup cost.** Entry and runtime support are linked once in the image.
- **Cost of used functionality.** Formatting, file I/O, networking and other features add their implementations when linked.
- **Application growth.** Additional behavior, data and specialized generic code can increase the image. Several instances of the same service may share machine code even when each instance needs storage at runtime.

In a [matched ESP32-S3 WROOM study](../../docs/rust-std-overhead.md#fixed-and-recurring-costs), an empty Rust application added 8,440 linked bytes over a C application on the same NuttX configuration. The first worker and its typed inbox added further code. Seven additional sequential instances of that same worker type increased the linked Rust image by only four bytes. These figures illustrate fixed and incremental code costs for the tested configuration. Concurrent instances still need runtime memory.

After [building your target](profiles.md#build-and-inspect-firmware), inspect `image-size.txt`, `image-layout.txt` and the final ELF in the output directory. Linked code and initialized data help identify which components account for flash growth. Check the actual image layout against the available application or bootloader partition when deciding whether it fits.

The [Rust std footprint analysis](../../docs/rust-std-overhead.md#what-rust-std-costs-on-nuttx) gives the measured breakdown by standard-library operation, including a matched C and Rust Blinky application. [RTOS performance comparisons](design-tradeoffs.md) presents the separate latency and memory comparisons with other execution models.

<span id="measure-memory-use"></span>

## RAM budget

Firmware needs memory for the kernel, static variables, stacks, device and application buffers, and dynamic allocations. Check the budget for each memory region. External RAM, when available, can have different access latency, DMA or execution restrictions from internal RAM.

| Memory requirement | Estimate it from |
| --- | --- |
| Static data and native reservations | Linked sections and the target configuration |
| Thread stacks | The requested stack size of each simultaneously active thread, plus native task overhead |
| Queues and buffers | Capacity × storage per item, plus management and in-flight storage |
| Other heap allocations | Maximum simultaneously live allocations, including native drivers and libraries |

A thread with a reserved 4 KiB stack needs that storage throughout its lifetime, even when its measured use is much lower. Similarly, a queue holding owned `Vec<u8>` values must account for the allocation behind each value as well as its queue slot. Count stacks and buffers allocated from a heap within its usage. Include the backing memory only once in the total RAM budget.

For the logger, suppose a consumer may be unavailable for 50 ms and the sensor may produce four extra records in a burst. If regular records arrive at 0, 10, 20, 30 and 40 ms before the consumer resumes, an initially empty queue must hold nine records during that pause. At 64 bytes of inline payload per record, that is 576 bytes, plus queue metadata and any records held by the producer or consumer.

Use bounded storage when the input rate and maximum payload are known. Allocate reusable buffers during initialization where allocation latency could interfere with deadlines. Check peak use, remaining contiguous free memory and memory reclaimed after restart on the target before reducing a stack or buffer reservation.

<span id="estimate-cpu-and-bus-cost-before-profiling"></span>

## CPU and peripheral bandwidth

Estimate work from the required rates and the physical operations needed to service them. For a periodic operation, calculate its share of one CPU with the following expression.

**CPU utilization = (operations per second × CPU cycles per operation) / CPU frequency**

At 240 MHz, the example logger has 2.4 million CPU cycles per second if its acquisition path is allocated 1% of one core. At 100 Hz, that gives 24,000 CPU cycles per sample. Include interrupt processing, wake-up and driver work in the estimate. If the complete path consumes 12,000 CPU cycles per sample, it uses 0.5% of one core. Add the costs of the processing and communications tasks separately.

Peripheral bandwidth imposes another limit. Reading 14 data bytes over 400 kbit/s I²C requires at least 126 clock periods for the data and acknowledgement bits, or 315 µs, before addressing, register selection and other transaction phases. At 100 reads per second, this part of the transfer consumes 3.15% of bus time. A task blocked on a transfer need not consume CPU for that interval.

A shared bus must also serve its other devices. Similarly, tasks running on multiple cores can contend for shared memory, buses and locks. When a workload approaches a physical limit, reducing the transfer volume, batching transactions or changing memory placement can matter more than optimizing Rust instructions.

<span id="size-the-queue-and-check-the-deadline-separately"></span>
<span id="measure-event-delivery"></span>

## Latency and deadlines

Average CPU utilization describes how much processing capacity a workload uses. Meeting a deadline depends on how long the complete operation takes, including time spent waiting for shared resources or other tasks.

For the logger, the 20 ms deadline covers the interval from data readiness, through interrupt delivery, task wake-up, bus reads and parsing, to completion of sample processing. A queue can prevent loss during a short interruption, but it adds waiting time. The nine-slot queue above accommodates the 50 ms consumer pause. The first record still misses its deadline.

<figure class="architecture-art architecture-art--compact">
  <img src="../../docs/assets/nxrs-queue-deadline.svg" alt="A record arriving at the start of a 50 ms pause misses its 20 ms deadline even though all nine arrivals fit in the queue." width="800" height="286" loading="lazy">
  <figcaption>The queue preserves the records during the pause. The consumer must resume sooner to meet the deadline.</figcaption>
</figure>

Keep time-critical acquisition independent of blocking storage or communications when those operations can delay samples. Use the target's scheduling policy to prioritize the necessary work. Bound lock contention, avoid unnecessary wake-ups and check that processing capacity exceeds the sustained arrival rate so the queue can drain after a burst.

The [services and concurrency guide](services.md#bound-execution-and-interference) explains the design of independent workers and bounded communication. A synchronous application can use the same latency and memory estimates for its control loop.

<span id="run-a-small-host-experiment"></span>
<span id="compare-equivalent-configurations"></span>
<span id="record-the-results"></span>
<span id="use-a-short-result-format"></span>

## Verify the budget on the target

Build the intended firmware with its production capabilities and optimization settings. Use a normal workload at the required rates, then repeat with the expected concurrent traffic, bursts and recovery paths. Host tests can exercise application logic. Physical CPU cycles, interrupt latency, bus timing and resource use require measurements on the target board.

From the NXRS checkout, open the [Memory Explorer](../../tools/memory-explorer/README.md) with the following command.

```sh
cargo run -p nxrs-memory-explorer --features gui --
```

Open the final ELF and its matching linker map, when available, to inspect linked sections and memory region budgets. For runtime analysis, [enable NuttX diagnostics and record a trace](../../docs/nuttx-memory-qualification.md#diagnostic-builds) of scheduling, interrupts and allocator calls. Collect heap and stack measurements separately. The viewer also imports [addressed memory snapshots](../../docs/nuttx-memory-qualification.md#inspect-addressed-snapshots) from supported debugger targets. Diagnostic recording uses additional memory and CPU time. Check achieved data rates and deadlines with the production firmware as well.

Use the measured results to identify which resource requires a design change.

| Observation | Investigate and act on |
| --- | --- |
| Flash capacity exceeded | Inspect retained code and dependencies. Remove unused functionality or reduce duplicate specializations. |
| RAM is exhausted at runtime | Identify allocation owners and stack high-water marks. Adjust measured reservations and reusable storage. |
| CPU usage exceeds the estimate | Attribute time to tasks and interrupts. Inspect transfers, repeated polling, unnecessary copies, allocation and wake-ups. |
| Deadlines are missed despite spare CPU | Examine blocked operations, interrupt-to-task latency, priority and contention, and time spent waiting in queues. |
| Samples disappear during export | Compare offered and completed sample counts, queue occupancy and output throughput. Change delivery or processing capacity without concealing loss. |

Compare builds with the same input rates, effective configuration, clocks and measurement boundaries. A latency percentile or maximum observed during a run characterizes that workload. A worst-case guarantee requires a bound covering the permitted workload and interference. Repeat the relevant timing, memory and correctness measurements after changing the design. The target results establish whether the application meets its rate, latency and memory requirements under the tested operating conditions.
