# What Rust std costs on NuttX

How much firmware space and RAM does ordinary Rust code add to NuttX? In this
matched C/Rust study, the empty Rust entry adds about 9.3 KiB of linked storage
and 144 B of static RAM. The next features depend on which library code the
image already retains and how many buffers and workers live at the same time.

Use the measurements below to choose APIs and estimate which costs merit a
closer target measurement. QEMU checks the stated workloads; physical timing and
recovery depend on the deployed board and profile.

## Setup and how to read the comparisons

The main comparisons use single-core, flat NuttX 13.1.1 on the Cortex-M33
MPS2 AN521 model in QEMU. Each C/Rust pair uses the same NuttX configuration,
priority and 16 KiB command stack request. C uses the native NuttX library
and GCC 14.2.1 at `-Os`. Rust uses the NXRS SDK based on
`nightly-2026-11-26`, with size optimization, fat link-time optimization
and immediate-abort panics unless specified. This compares the supported
toolchains as a developer would use them. Their code generators differ.
Where C needs floating-point formatting enabled or both programs need
networking, the test includes a separate empty build with those settings.

The empty programs show the **fixed cost** of the entry path. To measure the
**first use** of a feature, subtract the empty image built with the same
language and configuration. To see what **grows**, change one thing, such
as adding a formatting call site or keeping three more buffers alive.

- **Linked size** measures code, read-only data and the initial values of
  writable data that need storage in the image. Use it to find what a change
  pulls in. Use the packaged image to check the partition it will ship in.
  Alignment can make the two deltas differ.
- **Static RAM** covers reserved writable data. Heap checkpoints show memory
  occupied at specific points, including OS allocations and metadata. A
  buffer allocated and freed between checkpoints can escape those readings.
- **Behavior** comes from fresh boots that check output, errors and cleanup.
  QEMU supplies comparison evidence for those behaviors. Timing and deadline
  claims below come from separately documented physical measurements.

The suite contains 37 matched build pairs and 82 boots. Equivalent C rebuilds
differed by 36 B because some assertion paths were embedded in the image.
Differences of a few tens of bytes are near the resolution of the comparison.
Read each feature delta in context of its own baseline. If two features use
the same helper, adding their individual deltas double-counts that helper.
[Full setup and reproducible apps](../tests/rtos-bench/std-overhead/README.md) · [Measurement data](../tests/rtos-bench/std-overhead/results/mps2-an521.json)

### How compiler settings affect linked size

Compiler settings can change the flash cost of an operation. An independent
ESP32-S3 Motion Tracker comparison kept Rust std in both builds and isolated
the effect of LLVM's inlining threshold. The measurements below use the
MPS2 AN521 configuration described above. [Firmware compiler settings and measurements](build-system.md#firmware-compiler-optimization)

## Startup

Start with the smallest possible firmware change. Build the same shell
with either an empty C command or Rust's ordinary `fn main() {}`.
With no application work in either image, the difference shows what the
Rust entry and cleanup paths bring along in this configuration.

| Empty command | Linked size | Static RAM |
| --- | ---: | ---: |
| C | 119,452 B | 10,600 B |
| Rust | 128,996 B | 10,744 B |
| Rust minus C | **9,544 B** | **144 B** |

The Rust build already includes the state and code needed to clean up
standard output, even though this command never prints. Actually using
stdout can initialize additional storage, as the next experiment shows.
The startup difference is about 9.3 KiB. If a firmware slot has 32 KiB of
headroom, that would use nearly a third of it. For an application that
already links the same entry and cleanup code, the next feature's budget
starts with the existing Rust image.

NXRS keeps ordinary Rust task entry and checks linked size and RAM in
release profiles with footprint budgets. If startup consumes too much of
the margin, isolate initialization, first use and teardown before changing
the entry path. Test that any change preserves task cleanup, including
on restart. [SDK integration](nuttx-std.md) · [Native memory qualification](nuttx-memory-qualification.md)

## Logging and formatting

The fixed-buffer probe writes one integer into a caller-owned 32-byte array. The key expressions in the matched C and Rust programs are:

```c
char bytes[32];
int written = snprintf(bytes, sizeof(bytes), "samples=%u", value);
```

```rust
let mut bytes = [0; 32];
// std::io::Write is in scope.
let written = write!(&mut bytes[..], "samples={value}").is_ok();
```

Both destinations have fixed storage. The first call still links the integer conversion and formatting machinery. Further call sites can share those functions; `format!` also creates an owned string. The complete [C](../tests/rtos-bench/std-overhead/c/fmt-fixed.c) and [Rust](../tests/rtos-bench/std-overhead/rust/src/bin/fmt-fixed.rs) probes check the actual output.

<figure class="architecture-art architecture-art--compact">
  <img src="assets/std-overhead/formatting.svg" alt="C adds 84 bytes for each decimal site. Rust adds 1,236 for the first site and 160 for the next. Owned Rust formatting adds 1,320 and stdout adds 3,004 over the empty image." width="640" height="352" loading="lazy">
  <figcaption>Linked cost of making text and choosing a destination. The second call site's baseline already formats integers. The other bars use the corresponding empty image. <a href="assets/std-overhead/formatting.svg">Open the chart</a>.</figcaption>
</figure>

The first fixed-buffer integer formatting site adds 1,236 linked Rust bytes; a second adds 160
B. A comparable C site adds 84 B with printf already linked by the shell. The owned Rust string
retained 24 B of heap while live; first stdout use retained 1,104 B before exit. Float
formatting adds 9,528 linked Rust bytes in this test. A bounded destination does not establish
deadline safety if a formatter or sink blocks. NXRS uses bounded logging lines and admits typed
records for high-rate diagnostics.

For occasional diagnostics, check the incremental formatter cost in the linked application. For a high-rate sensor stream, use typed telemetry and let the logging or communications owner handle formatting and delivery outside the producer's deadline.

A matched CoreS3 Motion Tracker build retained 13 `Text<N>::write_char` bodies.
Sharing the non-ASCII UTF-8 encoder while keeping a direct ASCII store reduced
linked flash by 1,516 B with unchanged static RAM and message types. An Xtensa
QEMU instruction-timed benchmark reduced median emulated cycle counts by 39%
for ASCII and 16% for mixed UTF-8. Physical timing remains separate.

[Original detailed reference](https://github.com/yongkyuns/nxrs/blob/6b34010a7b47cf36c29c7fc016ed3c23c1396f87/docs/rust-std-overhead.md#logging-and-formatting).

## Filesystem

Consider a fixed-size record read. Both probes open the same NuttX file and read 11 bytes. The C version loops on `read`, handles interrupted and short reads, and closes the descriptor. The Rust operation is:

```rust
let mut file = File::open("/tmp/std-input")?;
let mut bytes = [0; 11];
file.read_exact(&mut bytes)?;
```

This excerpt omits the matching content, EOF and missing-file checks from the [complete Rust probe](../tests/rtos-bench/std-overhead/rust/src/bin/fs-file.rs) and [C probe](../tests/rtos-bench/std-overhead/c/fs-file.c). A whole-file read can grow storage with file size. Staged replacement also needs exclusive creation, write completion, synchronization, rename and failure cleanup. Those operations exercise different paths, which explains why measuring only a single `open` would miss much of the cost.

<figure class="architecture-art architecture-art--compact">
  <img src="assets/std-overhead/filesystem.svg" alt="Rust adds 848 linked bytes for a fixed read, 1,736 for a whole-file read, and 8,080 for staged replacement, while C adds 204, 592, and 532 respectively." width="640" height="284" loading="lazy">
  <figcaption>Three file workloads, each measured above the empty image in its own language. The same NuttX filesystem serves each pair. <a href="assets/std-overhead/filesystem.svg">Open the chart</a>.</figcaption>
</figure>

A descriptor costs 32 B of live heap in both C and Rust and is reclaimed on close. Fixed reads
add 848 Rust linked bytes versus 204 in C. Whole-file reads add 1,736 versus 592 B; staged
replacement adds 8,080 versus 532 B. Match the file operation and bound accepted input size. In
a controlled SDK build, replacing four owned invalid-open diagnostics with static errors saved
5,580 linked bytes with unchanged static RAM. [SDK
control](../tests/rtos-bench/std-overhead/controls/static-open-errors/README.md). Ordinary
access uses `std::fs`; owners define record limits, commit and recovery. Test persistence on the
real filesystem.

[Original detailed reference](https://github.com/yongkyuns/nxrs/blob/6b34010a7b47cf36c29c7fc016ed3c23c1396f87/docs/rust-std-overhead.md#filesystem).

## Collections and allocation

The matched buffers use C `malloc(128)` followed by `memset`, and Rust `Vec::with_capacity(128)` followed by `resize(128, value)`. One or four allocations remain live until their contents are validated and the buffers are released. This isolates storage capacity from growth and repeated allocation. [C and Rust fixture sources](../tests/rtos-bench/std-overhead/README.md).

<figure class="architecture-art architecture-art--compact">
  <img src="assets/std-overhead/buffers.svg" alt="One 128-byte buffer costs 136 bytes of native heap and four cost 544 in both C and Rust. Both return to zero above baseline after release." width="640" height="284" loading="lazy">
  <figcaption>Heap growth comes from keeping more buffers live. Both programs return to their starting heap level after each release. <a href="assets/std-overhead/buffers.svg">Open the chart</a>.</figcaption>
</figure>

The same allocator charges 136 B for a 128-byte allocation in C and Rust. Four coexist at 544 B
and return to baseline after release. Reserve storage before deadline-sensitive work, enforce
the application limit and measure actual growth/failure and reclamation. [Allocator
qualification](memory-qualification.md).

An inline array is useful for small known-size records. If a buffer requires heap storage, reserve it before starting acquisition, keep a separate maximum length, and reuse it through the worker's lifetime. A reservation does not by itself prevent a later `push` or `extend` from growing the allocation.

[Original detailed reference](https://github.com/yongkyuns/nxrs/blob/6b34010a7b47cf36c29c7fc016ed3c23c1396f87/docs/rust-std-overhead.md#collections-and-allocation).

## Threads, queues and clocks

| Matched operation | Native C | Rust `std` |
| --- | ---: | ---: |
| One worker start/join, linked bytes above empty image | 844 B | 4,024 B |
| Four queued 16-byte values, sampled live heap | 312 B (POSIX queue) | 136 B (FIFO) |
| Uncontended mutex, linked increment | 1,008 B | 544 B |
| Monotonic and wall-clock reads, linked increment | 84 B | 372 B |

The physical WROOM worker sweep showed stack reservations dominate recurring RAM: twenty 4 KiB
stacks account for 81,920 of 90,448 B thread-only heap growth. POSIX named queues and in-process
FIFO queues have different capabilities, so compare their storage and semantics at the required
capacity. Create bounded queues and workers at setup; measure ready and blocked delivery, actual
stack usage and contention on the selected board. [Physical worker
memory](rust-std-footprint.md) and [bounded channels](std-channel-performance.md).

[Original detailed reference](https://github.com/yongkyuns/nxrs/blob/6b34010a7b47cf36c29c7fc016ed3c23c1396f87/docs/rust-std-overhead.md#threads-queues-and-clocks).

## Networking

The first network feature can add two costs at once. The product may
enable the native stack, and the application may link a socket API.
A device already using IP starts from the second question. The test
builds an empty image with IPv4 loopback enabled to isolate that distinction.

Both UDP programs check an empty nonblocking receive, exchange one datagram
and close their sockets. Both TCP programs connect, send the same bytes and
observe end of stream after shutting down writes. The controls use
equivalent socket options, including address reuse for TCP, and the same
native backlog limit. Rust socket ABI checks run before both probes.

| Change | C added linked bytes | Rust added linked bytes |
| --- | ---: | ---: |
| Enable the native loopback stack in the empty image | 34,020 | 33,992 |
| Add the UDP operation above the network-enabled image | 1,132 | 1,184 |
| Add the TCP operation above the network-enabled image | 2,000 | 2,748 |

Enabling the stack cost about 33 KiB of linked code and 9 KiB of static RAM
in both images. With that configuration already present, the additional
Rust-over-C increment was 748 B for this TCP operation and 52 B for UDP,
close to the build-size variation for the latter. The sampled heap with
descriptors open was equal in each C/Rust pair. This makes the native
configuration the first budget question for a device adding IP, and
connection concurrency and buffer limits the relevant questions for a
networked product.

NXRS uses `std::net` for IP data and gives link management, TLS and
reconnect policy explicit owners. Loopback checks socket behavior without
a physical radio or TLS workspace. For a shipping connection, qualify
buffer occupancy and delivery under concurrent traffic, loss and
reconnects on that profile. [Socket qualification](../tests/nuttx-std/udp/README.md) · [Networking and storage guide](../website/guide/standard-library.md#networking-and-storage)

## Panic and recoverable errors

An invalid record needs an error the caller can handle. The matched C probe retains `EINVAL`; Rust measures the following two forms separately:

```rust
let kind = Error::from(ErrorKind::InvalidInput);
let diagnostic = Error::new(ErrorKind::InvalidInput, "invalid record");
```

The first retains the error kind, while the second also retains an owned diagnostic. The [kind-only](../tests/rtos-bench/std-overhead/rust/src/bin/error-kind.rs) and [owned-error](../tests/rtos-bench/std-overhead/rust/src/bin/error-owned.rs) probes each validate their error before releasing it. Keep recoverable errors typed so callers can decide whether to retry, reject or retire a resource. Fatal panic policy is a separate firmware configuration decision.

<figure class="architecture-art architecture-art--compact">
  <img src="assets/std-overhead/panic.svg" alt="Compared to the same immediate-abort app, trace-only adds 32,276 bytes and full diagnostics add 150,760 bytes of linked storage." width="640" height="284" loading="lazy">
  <figcaption>Linked cost of the three panic policies above the immediate-abort build. The test verifies default panic reporting without requesting a backtrace. <a href="assets/std-overhead/panic.svg">Open the chart</a>.</figcaption>
</figure>

The kind-only recoverable error adds 124 Rust linked bytes and 52 C bytes, with unchanged
sampled heap. An owned Rust diagnostic adds 5,656 linked bytes and retains 64 B live. Use typed
recoverable errors and format diagnostics only where reporting requires them. Full panic
reporting adds about 147 KiB over immediate abort. In this tested NuttX configuration, native C
abort and Rust reporting modes returned failure to NSH; immediate Rust abort caused a processor
trap and the shell did not respond during the one-second observation. Build policy, watchdog and
fatal recovery must be qualified together. [Native execution
requirements](architecture.md#embedded-execution-requirements).

NXRS selects immediate abort by default for NuttX release firmware and documents the alternatives in the [build policy](build-system.md#native-qualification-settings). Check the configured recovery behavior and watchdog on the actual target before relying on it.

[Original detailed reference](https://github.com/yongkyuns/nxrs/blob/6b34010a7b47cf36c29c7fc016ed3c23c1396f87/docs/rust-std-overhead.md#panic-and-recoverable-errors).

## WROOM Blinky footprint

The measured Blinky implementation ran one LED worker and a timed inbox. The current [Blinky tutorial](../website/guide/blinky.md) uses the timer HAL to publish independent events. The counts below describe the recorded revision.

A matched WROOM experiment at the [recorded source revision](assets/std-overhead/wroom.json) used the same NuttX configuration, 32 KiB entry stack, 4 KiB worker stack and six-transition workload. The C control uses native USERLED, a pthread, a condition variable and a fixed queue. The Rust builds use the LED HAL and bounded messaging. All three images completed the same workload twice in ESP32-S3 QEMU.

<figure class="architecture-art architecture-art--compact">
  <img src="assets/std-overhead/wroom-blinky.svg" alt="Pie chart of 179,612 linked bytes: matched C control 159,476, additional threads and messaging 5,960, formatting, logging and I/O 4,703, additional native code 2,748 and other increments 6,725." width="460" height="370" loading="lazy">
  <figcaption>The matched C control accounts for 88.8% of the Rust image's linked storage. The remaining slices show the estimated category contributions to the measured increase.</figcaption>
</figure>

| WROOM build | Linked text + initialized data | Unpadded image |
| --- | ---: | ---: |
| NuttX C control | 159,476 B | 212,608 B |
| Rust with default size optimization | 179,612 B | 214,868 B |
| Rust with preformatted terminal output | 178,512 B | 214,700 B |

The Rust build adds 20,136 linked bytes (12.6% over the C control). The increase in the unpadded file is 2,260 bytes (1.1%), because ESP32-S3 segments are aligned. All three merged flash files occupy 4 MiB including layout padding. Use linked size when attributing code growth and the actual flash image when checking a partition's capacity.

The C control includes the common kernel, shell, native driver and C application. The pie chart groups additional linked sections by their owning code or archive. Link-time optimization can inline code across component boundaries, so the category contributions are estimates. Removing the logging facade from the Rust workload saved 1,100 linked bytes while retaining the same output and error formatting.

### Fixed and recurring costs

A separate matched WROOM study used the default size-optimized build settings and varied the application while holding native configuration constant. Every image completed two QEMU runs. The table reports total linked code and initialized data for six Rust cases and five C controls.

| Workload | C | Rust | Rust over C |
| --- | ---: | ---: | ---: |
| Empty application | 156,730 B | 165,170 B | 8,440 B |
| First logging call | 156,842 B | 168,570 B | 11,728 B |
| One worker and typed inbox | 159,172 B | 176,332 B | 17,160 B |
| Eight instances of the same service type | 159,172 B | 176,336 B | 17,164 B |
| Eight message types, same payload layout | 159,172 B | 182,556 B | 23,384 B |
| Eight different message layouts | 159,224 B | 186,096 B | 26,872 B |

The empty application adds 8,440 B of fixed entry and runtime code. The first logging call adds another 3,288 B of incremental Rust-over-C cost, and the first worker and typed inbox add another 5,432 B. These shared paths are linked once when used. Seven additional instances of the same type add only 4 linked bytes, while distinct types can retain specialized Rust code. Sharing identical non-generic implementation paths can reduce this growth while preserving typed APIs.

The service instances in this experiment run sequentially. Concurrent workers need separate stacks, and live inboxes need their own bounded storage. Peak dynamic RAM, stack high-water and timing on hardware require separate measurements. See [measured thread and queue memory](rust-std-footprint.md) for those budgets.

[WROOM control sources, reproduction and measurement data](../tests/service-footprint/README.md#blinky-size-comparison).

## Read the detailed evidence

Use the headroom in the current release image to judge a linked cost.
Use a second call site or more simultaneously live objects to test
growth. When the deciding constraint is a deadline or fault recovery,
reproduce that condition on the target. These measurements favor keeping
ordinary std calls where their contracts fit and investigating specific
retained code, memory lifetimes or blocking behavior when a budget is tight.

- [Run the matched C/POSIX and Rust apps](../tests/rtos-bench/std-overhead/README.md).
- [Inspect exact sections, heap checkpoints, fault outcomes and build identities](../tests/rtos-bench/std-overhead/results/mps2-an521.json).
- [Read the physical thread, queue and packet measurements](rust-std-footprint.md).
- [Measure a change against an application budget](../website/guide/performance.md#define-the-workload-and-budget).
