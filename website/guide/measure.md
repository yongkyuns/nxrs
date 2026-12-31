# Measure firmware resources

Use this guide after [estimating the memory and timing budget](performance.md) and [building the intended firmware](profiles.md#build-and-inspect-firmware). It explains how to inspect linked memory, record runtime behavior and identify the dominant cost.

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
