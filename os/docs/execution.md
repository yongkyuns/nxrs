# Calling-task execution

Use Rust `std::thread` to create, wait for and join threads. This capability
supplies the selected native scheduling operation. A NuttX profile binds
`execution = "nuttx"` and defines the `scheduling.background` and
`scheduling.normal` priorities. Applications use `configure_current(Priority)`
without selecting an OS or duplicating those priority values.

The selected calling-thread priority uses
`libc::pthread_setschedprio(libc::pthread_self(), priority)`. The NuttX libc port
declares this scalar POSIX API. NuttX preserves any other scheduler parameters.
The matched ESP32-S3 tracker QEMU test passed full-rate export and reconnection,
with unchanged static RAM and stack reservations. The linked image uses 292
more bytes of code than the former C scheduler call.

## Numerical coprocessor context

The NuttX `with_vector_context` runs synchronous numerical work with the
calling task's vector coprocessor enabled and restores its prior enable state
when the operation returns or unwinds. ESP32-S3 JPEG and detector providers
share this scope. The NuttX save/restore path retains the task's CPENABLE mask
as part of the context frame. The CoreS3 stream fixture checks distinct
coprocessor register values across task switches and verifies migration to the
other core. The pinned context fix passed this test on hardware. The original
restore path failed it. Keep all native numerical execution inside the scope;
no worker, affinity change or shared lock is introduced by the scope itself.

## Separate memory heaps

Use `execution::memory::HeapCopy::new` to place an immutable `Copy` value in
the internal or external heap when `split_heap_available()` is true. The
copy owns its allocation and releases it on drop. The selected provider
validates the full range and alignment. Allocation and copying belong in
session setup, outside deadline-sensitive work.

The NuttX profile must declare the kernel heap as internal and the user heap
as external in `[memory]`. The build checks for flat execution and a separate
kernel heap. The board establishes the physical mapping. The adapter uses common NuttX
allocator and heap-membership APIs. Profiles without a declared mapping
return `Unsupported`.

## Resource snapshots

Enable the additive `probe` feature and call `execution::probe::snapshot()`
before and after a measured workload. An unbound provider returns
`Error::Unsupported`; it does not substitute host resources for target values.
No worker, queue, allocator hook or retained measurement buffer is added.

The snapshot reports:

| Value | Scope |
| --- | --- |
| `heap` | Native malloc/user arena, including allocator overhead and all callers |
| `kernel_heap` | Distinct accessible kernel arena, when configured; never duplicates a shared user arena |
| `total_bytes`, `used_bytes`, `free_bytes` | Arena totals at the snapshot |
| `largest_free_block_bytes` | Largest free chunk including allocator headers, not a promised maximum payload |
| `peak_used_bytes` | Arena high-water since initialization, not just this measurement window |
| `stack` | Calling task's reserved stack and lifetime fill-pattern high-water estimate |
| `task_cpu.run_time` | Cumulative runtime charged to this same task, including its current slice |
| `task_cpu.sampled_at` | Matching performance-clock sample time for the CPU percentage denominator |

Heap counters exclude static RAM and mapped read-only model data. A task stack
can already be counted in an arena; do not add it again to heap usage. Stack
coloration is an estimate: reserved stack frames that did not overwrite the fill
pattern are not observed. Source stack storage sizes and final image sections
are separate evidence.

Call snapshots outside the timed inner loop. `mallinfo()` traverses allocator
state and can take its lock, while stack coloration scans reserved stack memory.
CPU sampling follows those operations. A difference between two CPU snapshots
includes the trailing snapshot's work and any earlier reporting inside the
window. The fill-pattern high-water also includes the probe itself. The arenas
and task counters are read in sequence, not as one atomic system snapshot.

### NuttX configuration

Heap observations use the selected allocator's native `mallinfo`. A separate
kernel heap is reported only for a flat build with `CONFIG_MM_KERNEL_HEAP`.
Stack observations need a flat build and `CONFIG_STACK_COLORATION`.

The CPU counter needs a flat single-core build with
`CONFIG_SCHED_CRITMONITOR`, `CONFIG_SCHED_CRITMONITOR_MAXTIME_THREAD=0`,
`CONFIG_ARCH_PERF_EVENTS`, and `CONFIG_PERF_OVERFLOW_CORRECTION`. Native user
access to performance events must be disabled. The probe also checks for a
64-bit native `clock_t` and an initialized nonzero performance-clock frequency.
Missing support yields `None`, distinct from a measured zero duration.

The counter reads the calling task's accumulated scheduler runtime plus its
current slice under a short critical section, then uses `perf_convert` to
match `perf_gettime`. Overflow correction extends the ESP32-S3's 32-bit CPU
counter; raw counter subtraction would be invalid across its approximately
18-second wrap at 240 MHz. The existing pinned NuttX patch initializes its
frequency during boot. SMP is deliberately unavailable because that patchset's
overflow epoch is shared while the hardware counters are per CPU.

Subtract `run_time` observations from the same live task and divide by their
`sampled_at` difference to report that task's share of one core. Reject a zero
or backwards sample interval. Both values come from the same native counter
capture, so the numerator and denominator include the same boundary/probe work.
This interval is separate from an inner loop's wall-time measurement. Keep the
performance-clock configuration unchanged between observations. Native runtime can
include interrupt intervals while the task is scheduled. It does not establish
whole-system load or a worst-case execution bound. Physical clock accuracy,
instrumentation overhead and long-run behavior still require target execution;
host API tests or a successful cross-build do not establish those measurements.

The field meanings and conversion follow the pinned NuttX
[allocator header](https://github.com/apache/nuttx/blob/4268617f28ad0ed7e900a081ea1b33c9347458b3/include/malloc.h),
[scheduler accounting](https://github.com/apache/nuttx/blob/4268617f28ad0ed7e900a081ea1b33c9347458b3/sched/sched/sched_critmonitor.c),
and [performance-clock implementation](https://github.com/apache/nuttx/blob/4268617f28ad0ed7e900a081ea1b33c9347458b3/sched/clock/clock_perf.c).
