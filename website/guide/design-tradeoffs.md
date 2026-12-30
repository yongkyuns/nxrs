# Execution models and tradeoffs

Choose a firmware environment according to how your application acquires resources, makes progress while operations block, and uses memory. A compact control loop and a connected device with a filesystem and radio have different requirements.

NXRS uses Rust's standard library with platform-specific implementations. This chapter compares its current embedded runtime and development model with native NuttX, Zephyr, FreeRTOS and Embassy, and examines measured timing and memory costs. See [current status](status.md) for supported targets and qualification.

## Where NXRS fits

For the current embedded targets, the NuttX real-time operating system (RTOS) provides scheduling, native drivers, filesystem and networking facilities, and board support. Its interfaces are guided by POSIX. Rust's standard library uses those interfaces through the target's C library bindings. NXRS supplies the target integration, reusable Rust components and build-time device composition. [Architecture overview](overview.md) follows calls across those boundaries.

This approach is useful when firmware shares protocols, algorithms or tests with computer software, or when application behavior must survive a change of board. Budget the configured OS, selected Rust dependencies, thread stacks and native resources against that reuse.

## Compare development models

The following comparison describes typical application interfaces. Each project supports different architectures and configurations. Choose a specific release, board, and workload when evaluating performance or support.

<div class="wide-table" role="region" aria-label="Compare development models" tabindex="0">

| Environment | Application and execution model | Hardware and configuration |
| --- | --- | --- |
| **NXRS on NuttX** | Rust `std`, preemptible OS threads, bounded Rust communication and explicit capability lifetimes | Cargo dependencies, TOML profiles and overlays, native NuttX Kconfig and board support |
| **Apache NuttX directly** | POSIX-oriented C/C++ and NuttX interfaces, native tasks and threads | Kconfig, board support and the NuttX virtual filesystem and driver interfaces |
| **Zephyr** | Native kernel threads, work queues, timers and synchronization. Services and drivers integrate with its kernel APIs | Devicetree describes hardware and its initial configuration; Kconfig selects software and kernel options |
| **FreeRTOS** | Native tasks, queues, notifications and synchronization primitives. The application selects the other libraries it needs | MCU port, hardware SDK, kernel configuration and project build system |
| **Embassy** | Rust async tasks polled by an executor. Tasks cooperate by yielding when they wait, with interrupt-driven execution options | Rust HALs, Cargo features and target-specific peripheral configuration |

</div>

Read the interfaces in the projects’ own documentation. [NuttX architecture and standards](https://nuttx.apache.org/docs/latest/introduction/about.html), [Zephyr kernel services](https://docs.zephyrproject.org/latest/kernel/services/index.html), [Zephyr devicetree](https://docs.zephyrproject.org/latest/build/dts/index.html) and [Kconfig](https://docs.zephyrproject.org/latest/build/kconfig/index.html), [FreeRTOS kernel overview](https://freertos.org/Why-FreeRTOS/What-is-FreeRTOS), and the [Embassy Book](https://embassy.dev/book/).

A direct NuttX application has access to the same underlying operating system. NXRS's contribution is a Rust-facing development model with validated device composition and portable capability contracts. Zephyr's separation of hardware description and software configuration is a useful design reference for NXRS profiles. FreeRTOS provides a focused kernel interface that can suit applications already organized around a vendor's drivers and libraries. Embassy offers a cooperative Rust execution model that is particularly useful when many concurrent operations spend their time waiting and dedicated stacks would consume scarce SRAM.

## Choose how work makes progress

Consider a receiver collecting a sample every 10 ms while an independent communications component occasionally waits for a network write.

- Acquisition owns its device readiness, sampling and timestamps. It waits for a hardware event and drains available measurements.
- The consumer receives normalized observations through a bounded typed handoff. Computation can occur synchronously in the consumer when its work fits the deadline.
- Communications can block on network readiness in an appropriate execution context. The sampling owner continues to make progress and applies a declared loss policy if a downstream consumer cannot keep up.

A preemptive scheduler can give a ready higher-priority acquisition thread execution while another thread is blocked or doing lower-priority work. That property still depends on interrupt latency, synchronization and resource contention. A high-priority thread can wait behind a lower-priority owner of a shared resource. Priority inheritance can reduce that form of inversion, but lock-hold duration and potential allocation or I/O inside a critical section still matter.

A cooperative executor keeps the state of pending tasks between polls, often sharing a stack across many tasks. A long synchronous computation inside a poll delays other tasks on that executor until it returns control. Interrupts and separate execution contexts can provide different progress guarantees when the application arranges them.

NXRS uses the fewest independent threads that satisfy its progress requirements. [Services and concurrency](services.md) describes how to make those requirements, admission rules and shutdown explicit. [Performance and memory](performance.md) shows how to budget and measure the resulting design.

## Understand the measured costs

Published benchmarks compare specific configurations. The results below answer two narrower questions.

### What does bounded message delivery cost?

The November 17 WROOM study used an ESP32-S3 at 240 MHz on a single core, with radios and PSRAM disabled. Both implementations ran the same Rust producer/consumer workload with four producers and eight queue slots. NXRS used NuttX Rust `std::sync::mpsc::sync_channel`, and the Zephyr arm used native message queues and threads.

<figure class="architecture-art architecture-art--compact">
  <img src="../../docs/assets/nxrs-message-comparison.svg" alt="The largest of three per-run p99 delivery values on WROOM. NuttX Rust std and Zephyr native queues are approximately 50 and 52 microseconds for 16-byte messages, and approximately 85 microseconds for 64-byte messages." width="800" height="480" loading="lazy">
  <figcaption>Offer-to-reception latency includes queue residence and scheduling. The bars show the largest per-run p99 over three runs.</figcaption>
</figure>

| Workload | NuttX Rust std | Zephyr native |
| --- | ---: | ---: |
| 16-byte stream, largest p99 | 50.375 µs | 52.000 µs |
| 64-byte stream, largest p99 | 85.438 µs | 85.313 µs |
| Separate sustained 16-byte case | 268,505 deliveries/s | 234,835 deliveries/s |

Both delivered admitted messages in per-producer order under this workload. The similar stream tails show that the Rust delivery interface can operate in the same latency range as the native queue on this setup. An earlier Pico 2 W comparison had a higher 16-byte stream p99 for std than Zephyr (81 µs versus 65 µs). The hot-path placement review on Pico is incomplete. Hardware, workload and build details affect the outcome. See the [measured results and method](../../docs/rtos-comparison.md#message-delivery-on-wroom).

### What does independent execution cost?

A separate single-core WROOM experiment ran 20 services with 480 slots of 64 bytes each. Each long-handler pass offered and delivered 3,900 events, with deadlines of 20, 40 or 80 ms depending on the event class. The threaded variants requested 4 KiB per worker. The Embassy arm shared an 8 KiB stack and retained its task state between polls.

| Configuration | Accounted RAM | Deadline misses per long-handler pass |
| --- | ---: | ---: |
| NuttX C, native threads and POSIX queues | 218,940 B | 0–1 |
| NuttX Rust, same native adapter | 218,940 B | 1–7 |
| Zephyr C, native threads and queues | 204,060 B | 0–6 |
| Embassy Rust, cooperative tasks | 61,184 B | 1,285–1,286 |

The cooperative configuration needed substantially less RAM. Its long synchronous handlers delayed other tasks on the executor during this experiment, and around one third of events missed their specified deadline. The threaded configurations paid for independent stacks, and their scheduling allowed peers to run while a handler was still active. These totals include more than execution storage and describe the selected APIs. The [service RAM experiment](../../docs/rtos-comparison.md#service-ram-and-deadline-behavior) explains the accounting and why the native-adapter totals differ from NXRS's ordinary Rust channels.

The measurements characterize latency and memory for the tested workloads and configurations. For a product, choose realistic handler costs, stack limits, queue sizes, interference and recovery cases, and repeat the experiment on the target.

## Decide what to qualify

Before selecting a firmware architecture for a product, work through the constraints that could affect the decision.

| Constraint | What to evaluate |
| --- | --- |
| Hardware coverage | Confirm the native board support, required drivers, clocks, interrupts, memory regions and radio coexistence. |
| Execution | Describe latency requirements and independent progress. Include worst-case I/O, preemption and overload. |
| Memory | Account for linked image sections, thread or task storage, queues, persistent buffers, native allocations and peak heap. |
| Software portability | Identify standard-library requirements, dependency target support and device contracts. Test the same useful behavior on the intended targets. |
| Recovery | Test startup failure, cancellation, disconnect, restart and device teardown. |
| Toolchain and maintenance | Review the pinned native and Rust dependencies, available emulation levels, and the changes needed to keep them current. |

Start with [the component architecture](overview.md), then choose a [device boundary](hardware.md) and [design the application's ownership and lifecycle](services.md#designing-an-application). Use [Testing and troubleshooting](testing.md) and the [current qualification status](status.md) to distinguish what has been tested from what your product still needs.
