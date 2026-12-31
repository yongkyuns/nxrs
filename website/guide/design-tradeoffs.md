# RTOS performance comparisons

Firmware developers need to know how familiar Rust abstractions affect code size, RAM and timing on a microcontroller. These comparisons put measured NXRS workloads alongside native RTOS code and other execution models. They provide a basis for evaluating a target, with the complete measurement setup and limitations in the linked references.

<span id="execution-models-and-tradeoffs"></span>
<span id="where-nxrs-fits"></span>

## Comparison scope

The comparisons use selected workload and hardware configurations. The [architecture overview](overview.md) explains why NXRS uses standard Rust and what NuttX supplies. [Performance and memory](performance.md) explains the resource model. [Measure firmware resources](measure.md) covers the measurement workflow.

## Compare development models

The following comparison describes typical application interfaces. Each project supports different architectures and configurations. Choose a specific release, board, and workload when evaluating performance or support.

<div class="wide-table" role="region" aria-label="Compare development models" tabindex="0">

| Environment | Application and execution model | Hardware and configuration |
| --- | --- | --- |
| **NXRS on NuttX** | Rust `std`, preemptible OS threads, optional typed messaging and explicit capability lifetimes | Cargo dependencies, TOML profiles and overlays, native NuttX Kconfig and board support |
| **Apache NuttX directly** | POSIX-oriented C/C++ and NuttX interfaces, native tasks and threads | Kconfig, board support and the NuttX virtual filesystem and driver interfaces |
| **Zephyr** | Native kernel threads, work queues, timers and synchronization. Services and drivers integrate with its kernel APIs | Devicetree describes hardware and its initial configuration; Kconfig selects software and kernel options |
| **FreeRTOS** | Native tasks, queues, notifications and synchronization primitives. The application selects the other libraries it needs | MCU port, hardware SDK, kernel configuration and project build system |
| **Embassy** | Rust async tasks polled by an executor. Tasks cooperate by yielding when they wait, with interrupt-driven execution options | Rust HALs, Cargo features and target-specific peripheral configuration |

</div>

Read the interfaces in the projects’ own documentation. [NuttX architecture and standards](https://nuttx.apache.org/docs/latest/introduction/about.html), [Zephyr kernel services](https://docs.zephyrproject.org/latest/kernel/services/index.html), [Zephyr devicetree](https://docs.zephyrproject.org/latest/build/dts/index.html) and [Kconfig](https://docs.zephyrproject.org/latest/build/kconfig/index.html), [FreeRTOS kernel overview](https://freertos.org/Why-FreeRTOS/What-is-FreeRTOS), and the [Embassy Book](https://embassy.dev/book/).

The table describes the APIs and configuration models for interpreting the measurements. The comparisons below use specific NuttX, Zephyr and Embassy configurations; FreeRTOS is included for interface context.

<span id="choose-how-work-makes-progress"></span>

Preemptive threads and cooperative tasks offer different progress and memory characteristics depending on how work waits and how long handlers run. See [concurrency](overview.md#concurrency) for the design pattern and [Services and concurrency](services.md) for a Rust implementation.

## Understand the measured costs

The comparisons below concern specific firmware builds and workloads.

<span id="what-does-bounded-message-delivery-cost"></span>

### Bounded message delivery

The matched WROOM comparison uses an ESP32-S3 at 240 MHz on a single core, with radios and PSRAM disabled. Both implementations ran the same Rust producer/consumer workload with four producers and eight queue slots. NXRS used NuttX Rust `std::sync::mpsc::sync_channel`, and the Zephyr arm used native message queues and threads.

<figure class="architecture-art architecture-art--compact">
  <img src="../../docs/assets/nxrs-message-comparison.svg" alt="The largest of three per-run p99 delivery values on WROOM. NuttX Rust std and Zephyr native queues are approximately 50 and 52 microseconds for 16-byte messages, and approximately 85 microseconds for 64-byte messages." width="800" height="480" loading="lazy">
  <figcaption>Offer-to-reception latency includes queue residence and scheduling. The bars show the largest per-run p99 over three runs.</figcaption>
</figure>

| Workload | NuttX Rust std | Zephyr native |
| --- | ---: | ---: |
| 16-byte stream, largest p99 | 50.375 µs | 52.000 µs |
| 64-byte stream, largest p99 | 85.438 µs | 85.313 µs |
| Separate sustained 16-byte case | 268,505 deliveries/s | 234,835 deliveries/s |

Both delivered admitted messages in per-producer order under this workload. The similar stream tails show that the Rust delivery interface can operate in the same latency range as the native queue on this setup. Repeat the comparison on your target because hardware, workload and build settings affect delivery latency. See the [measured results and method](../../docs/rtos-comparison.md#message-delivery-on-wroom).

<span id="what-does-independent-execution-cost"></span>

### Independent execution

A separate single-core WROOM experiment ran 20 services with 480 slots of 64 bytes each. Each long-handler pass offered and delivered 3,900 events, with deadlines of 20, 40 or 80 ms depending on the event class. The threaded variants requested 4 KiB per worker. The Embassy arm shared an 8 KiB stack and retained its task state between polls.

| Configuration | Accounted RAM | Deadline misses per long-handler pass |
| --- | ---: | ---: |
| NuttX C, native threads and POSIX queues | 218,940 B | 0–1 |
| NuttX Rust, same native adapter | 218,940 B | 1–7 |
| Zephyr C, native threads and queues | 204,060 B | 0–6 |
| Embassy Rust, cooperative tasks | 61,184 B | 1,285–1,286 |

The cooperative configuration needed substantially less RAM. Its long synchronous handlers delayed other tasks on the executor during this experiment, and around one third of events missed their specified deadline. The threaded configurations paid for independent stacks, and their scheduling allowed peers to run while a handler was still active. These totals include more than execution storage and describe the selected APIs. The [service RAM experiment](../../docs/rtos-comparison.md#service-ram-and-deadline-behavior) explains the accounting and why the native-adapter totals differ from NXRS's ordinary Rust channels.

For linked firmware size, the [matched C/Rust overhead study](../../docs/rust-std-overhead.md) separates startup cost, first use of library features and additional code as application types grow.

The measurements characterize latency and memory for the tested workloads and configurations. For a product, choose realistic handler costs, stack limits, queue sizes, interference and recovery cases, and repeat the experiment on the target.

<span id="decide-what-to-qualify"></span>

For your application, establish resource limits and deadlines using [the performance guide](performance.md), then [measure the target firmware](measure.md). The [engineering comparison](../../docs/rtos-comparison.md) provides the full results and reproduction details.
