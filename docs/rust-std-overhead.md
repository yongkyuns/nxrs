# What Rust std costs on NuttX

A firmware developer choosing between Rust's standard library and native
C/POSIX needs to know whether the same job still fits on the board, meets its
deadlines, and recovers from failure. The choices are familiar on a desktop.
On a microcontroller, the kernel, application and retained library code
share the storage available to the firmware image. Worker stacks, packet buffers and
allocations compete for limited RAM. A diagnostic that blocks its caller
can delay a sensor read. A fault that stops execution can take the entire
device offline.

Rust's standard library offers portable APIs and ownership rules for files,
buffers and threads. The question for NXRS is what those APIs retain or do
at runtime beyond the native operation. Both languages use the same NuttX
kernel in this study. Differences can come from the API's contract, the
library implementation, or the compiler. Three costs recur in the results. Starting a Rust command has a fixed cost. Introducing an operation
can link code that later calls share. Each live worker or buffer can still
consume RAM, and each call can still do work or wait. Treating all three as
a single overhead figure can lead to optimizing the wrong thing.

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

A diagnostic has two jobs. It turns a value into text and sends that text
somewhere. On an embedded system, it matters whether those jobs use a
caller-owned buffer, allocate an owned string, or wait on a shared sink.
A single call in a high-rate worker can make a slow console part of that
worker's deadline.

The first comparison formats the same integer field into fixed storage.
Then the test adds a second call site with the same integer type. Here is
the Rust operation.

```rust
use std::io::{self, Write};

fn write_status(mut destination: &mut [u8], dropped: u32) -> io::Result<()> {
    write!(destination, "dropped={dropped}")
}
```

The C counterpart checks whether the formatted length fits, including
room for the terminating byte.

```c
#include <stdio.h>

int write_status(char *destination, size_t capacity, unsigned dropped)
{
    int count = snprintf(destination, capacity, "dropped=%u", dropped);
    return count >= 0 && (size_t)count < capacity ? count : -1;
}
```

<figure class="architecture-art architecture-art--compact">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="assets/std-overhead/formatting-dark.svg">
    <img src="assets/std-overhead/formatting.svg" alt="C adds 84 bytes for each decimal site. Rust adds 1,236 for the first site and 160 for the next. Owned Rust formatting adds 1,320 and stdout adds 3,004 over the empty image." width="640" height="352" loading="lazy">
  </picture>
  <figcaption>Linked cost of making text and choosing a destination. The second call site's baseline already formats integers. The other bars use the corresponding empty image. <a href="assets/std-overhead/formatting.svg">Open the chart</a>.</figcaption>
</figure>

The first Rust site retains shared integer formatting. At 160 B, the second
site costs about one eighth as much in linked bytes because it shares that
code. Neither fixed-buffer program changed occupied heap at the sampled
points. C's small increments reflect the firmware shell already retaining
much of `printf`. They show what the C application adds to this image.

The destination also determines how long the result occupies memory.
The owned string retained 24 B of Rust heap while live. The first print to
stdout left 1,104 B live before exit, with lazy initialization and line
buffering. That is a first-use cost. The test does not establish a per-line
allocation rate or account for time waiting on the sink.

Changing the **type** reaches a different formatter. The derived `Debug`
output for a two-field struct needed about 3 KiB of linked Rust code and data.
Formatting a single `f32` to three decimals added **9,528 linked bytes** and
retained decimal conversion code and tables. C added 88 B in a configuration whose empty
image had already grown about 2 KiB to support float formatting. Displaying
an occasional integer is a modest linked cost in most images with room for
the entry path. Adding a float formatter solely for one optional log can
consume a meaningful part of the remaining flash on a small target.

The NXRS log facade renders into a bounded 256-byte line and filters by
level before formatting. The caller still performs that work. High-rate
paths can send typed diagnostic records and format them at the consumer.
For firmware with a logging deadline, the relevant follow-up is to measure
the configured sink with its queue full or its reader stopped, including
what happens to the calling worker. [Log facade](../service/logging/src/facade.rs) · [Logging sink qualification](../tests/logging/README.md)

## Filesystem

Firmware may read a fixed settings header, load a complete asset, or
replace saved state safely. Those are different contracts. A fixed-size
read needs a descriptor and caller storage. An owned read can grow a
buffer. Replacing a record must also handle a partial update without
discarding the published copy. A benchmark that measures only `open`
and `read` misses that path.

```rust
use std::fs::File;
use std::io::{self, Read};
use std::path::Path;

fn read_header(path: &Path) -> io::Result<[u8; 11]> {
    let mut bytes = [0; 11];
    File::open(path)?.read_exact(&mut bytes)?;
    Ok(bytes)
}
```

The read probes use the same 11-byte file on tmpfs and check the content,
end of file and missing-file error. The C whole-file probe allocates from
the recorded length of a stable file. Rust's `fs::read` handles growth
while reading to EOF, which requires a more general read path. The
replacement programs stage, sync, close and rename a file. Both verify
that a failed rename preserves the old record and clears the staging file.

<figure class="architecture-art architecture-art--compact">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="assets/std-overhead/filesystem-dark.svg">
    <img src="assets/std-overhead/filesystem.svg" alt="Rust adds 848 linked bytes for a fixed read, 1,736 for a whole-file read, and 8,080 for staged replacement, while C adds 204, 592, and 532 respectively." width="640" height="284" loading="lazy">
  </picture>
  <figcaption>Three file workloads, each measured above the empty image in its own language. The same NuttX filesystem serves each pair. <a href="assets/std-overhead/filesystem.svg">Open the chart</a>.</figcaption>
</figure>

With the fixed read, Rust added 644 linked bytes over the C increment.
The live descriptor cost was **32 B in both**, released on close. This
makes ordinary `File` and caller-owned storage a reasonable starting point
for small, fixed records. For a whole-file read, the resource risk grows
with the number of bytes accepted into memory, so the firmware still
needs an input limit when it cannot trust the file size.

The staged replacement gap was much larger. In the measured SDK,
`OpenOptions` checks invalid flag combinations using an owned diagnostic
error. That error carries string formatting methods, which retain Unicode
data even in a program that never prints the error. Replacing those four
constructors with static diagnostics in a controlled SDK build saved
**5,580 B** with unchanged static RAM. The test still passed replacement and
rollback, and a separate check verified all four error kinds and display
messages. A cache of downloaded GNSS data is one reason a firmware product
might need this path. Its integrated size also depends on the I/O and
formatting code the firmware already uses. [SDK control](../tests/rtos-bench/std-overhead/controls/static-open-errors/README.md) · [GNSS byte attribution](https://github.com/yongkyuns/nxrs/blob/9c23434e8a9fcc30a38b008aae3b8f4b789c696e/tests/gnss-language-comparison/RESULTS.md#exact-attribution-of-the-incremental-gap)

NXRS uses `std::fs` and `std::io` for ordinary file access and leaves
record sizing and recovery with the owner. For size-constrained firmware,
the promising improvement is to remove avoidable cost in the shared SDK
while preserving the operation. The static-error candidate still needs
compatibility review for callers that inspect the error payload and an
A/B build of firmware that already uses the file APIs. Power-loss
durability needs a separate test on the deployed filesystem and medium.
[Storage failure qualification](nuttx-storage.md)

## Collections and allocation

A RAM budget must account for the size and lifetime of the buffers that
can coexist. Reserving a vector at setup makes the allocation point
predictable, provided producers reject input above the chosen limit.
Rust's capacity and the application's admission limit are separate. In
this example the caller reserves at least `limit` bytes first.

```rust
fn append_bounded(bytes: &mut Vec<u8>, input: &[u8], limit: usize) -> bool {
    if bytes.capacity() < limit || bytes.len() > limit || input.len() > limit - bytes.len() {
        return false;
    }
    bytes.extend_from_slice(input);
    true
}
```

The matched probe compares `Vec::with_capacity(128)` with `malloc(128)`.
It holds one or four buffers live, checks the contents, and releases them
in three cycles. The payload size and native allocator stay the same.

<figure class="architecture-art architecture-art--compact">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="assets/std-overhead/buffers-dark.svg">
    <img src="assets/std-overhead/buffers.svg" alt="One 128-byte buffer costs 136 bytes of native heap and four cost 544 in both C and Rust. Both return to zero above baseline after release." width="640" height="284" loading="lazy">
  </picture>
  <figcaption>Heap growth comes from keeping more buffers live. Both programs return to their starting heap level after each release. <a href="assets/std-overhead/buffers.svg">Open the chart</a>.</figcaption>
</figure>

The allocator charged 136 B per buffer in both images, including 8 B above
the requested payload. The extra three buffers consumed 408 B while they
coexisted. There was no per-buffer Rust heap premium in this case. A
growing collection is a different test. Reallocation can briefly need
space for both old and new storage, and a nominal total of free bytes says
little about the largest available block after a long run.

NXRS uses fixed records and bounded ownership transfers where size matters.
Count allocator calls across setup, first use and steady work when the goal
is to keep allocation out of a deadline-sensitive path. Use native heap
and stack measurements for overall headroom, especially during overload,
failed admission and restart. [Rust allocation probes](memory-qualification.md) · [Native allocator and stack measurements](nuttx-memory-qualification.md)

## Threads, queues and clocks

A worker is worth its stack when it needs to make progress independently.
Embedded systems can afford fewer lightly used workers because each
live worker reserves stack memory, including while waiting. Message
delivery also has to bound what accumulates when a producer runs ahead.

The thread probe creates and joins one worker with the same 4 KiB stack
request. Rust adds **4,024 linked bytes** over its empty image and C adds
**844 B**. The Rust closure trampoline and join/result machinery account
for part of the difference. For recurring RAM, the physical WROOM sweep
is more informative. Twenty 4 KiB stack requests accounted for **81,920 B**
out of **90,448 B** of observed thread-only heap growth. Stack provision
dominated that case. Choose worker count and usable stack headroom before
tuning the small bookkeeping costs. [Physical RAM ledger](rust-std-footprint.md#ram)

Queues illustrate why the API contract belongs next to the result. The
NuttX C named queue and Rust FIFO each accept four 16-byte messages,
reject a fifth and drain in order. The sampled heap increase while full
was **312 B for C** and **136 B for Rust**. The POSIX queue includes namespace,
descriptor and priority machinery. A typed FIFO is a good fit when
producers and the receiver share a lifetime and need one in-process
inbox. The same numbers say little about a design that needs named
queues or prioritization.

```rust
use std::sync::mpsc::{Receiver, SyncSender, TrySendError};

fn submit(
    send: &SyncSender<[u8; 16]>,
    sample: [u8; 16],
) -> Result<(), TrySendError<[u8; 16]>> {
    send.try_send(sample)
}

fn run(inbox: Receiver<[u8; 16]>, mut handle: impl FnMut([u8; 16])) {
    while let Ok(sample) = inbox.recv() {
        handle(sample);
    }
}
```

Create the bounded queue once. The receiver waits for work, handles an
event and returns to the wait. Slot count bounds inline payload storage.
A queued handle can refer to more memory, so bound the backing store too.
The qualified NXRS NuttX implementation preallocates the ring and uses the
native wakeup path. For tight deadlines, a ready queue and a sleeping
receiver are separate tests. The latter includes a wakeup and scheduling,
and results depend on board and priority configuration. The uncontended
mutex control added 544 B in Rust and 1,008 B in C. If lock contention is a
deadline concern, measure how long the higher-priority task can be delayed
on the deployed configuration.
[Bounded-channel implementation and physical timing](std-channel-performance.md)

Clocks are a small linked cost in the same suite. Reading monotonic and
wall time added 372 B in Rust and 84 B in C. In a periodic loop, clock
resolution and dispatch delay are more useful to measure than that flash
difference. NXRS uses `Instant` to calculate deadlines and `SystemTime`
for wall-clock reads. The time HAL supplies setting and adjustment.
[Time HAL](../shared/time/README.md) · [Fixture measurements](../tests/rtos-bench/std-overhead/results/mps2-an521.json)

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
reconnects on that profile. [Socket qualification](../tests/nuttx-std/udp/README.md) · [Networking and storage guide](../website/guide/io.md)

## Panic and recoverable errors

A device that loses a connection or reads a bad record normally needs to
retry, report failure or keep operating with degraded input. That is a
`Result` path. A panic policy addresses a different question about what
happens when execution cannot safely continue. The policy affects whether
failure is confined to a command or reaches the board's fault handler.

Error values also differ in cost. A typed error kind identifies what
happened. Keeping an owned diagnostic in the error introduces storage and
formatting code even if the checking code only inspects the kind.

```rust
use std::io::{Error, ErrorKind};

fn invalid_record() -> Error {
    ErrorKind::InvalidData.into()
}

fn with_diagnostic() -> Error {
    Error::new(ErrorKind::InvalidData, "invalid record header")
}
```

The kind-only probe added 124 B in Rust and 52 B in C, with unchanged
sampled heap. The Rust owned-message probe added **5,656 linked bytes**
and held 64 B of native heap while live. The C probe held a copied string
beside the integer code and added 108 linked bytes. The difference is a
consequence of what the Rust error object makes available to its consumer,
including formatting and drop methods. A typed error is a practical
default for routine recovery. A diagnostic that will never be read can
cost more than the operation it describes.

For panics, the study changes the build policy within the same Rust app
and deliberately takes the fault path. A native C `abort()` call supplies
the behavior reference on that NuttX profile.

<figure class="architecture-art architecture-art--compact">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="assets/std-overhead/panic-dark.svg">
    <img src="assets/std-overhead/panic.svg" alt="Compared to the same immediate-abort app, trace-only adds 32,276 bytes and full diagnostics add 150,760 bytes of linked storage." width="640" height="284" loading="lazy">
  </picture>
  <figcaption>Linked cost of the three panic policies above the immediate-abort build. The test verifies default panic reporting without requesting a backtrace. <a href="assets/std-overhead/panic.svg">Open the chart</a>.</figcaption>
</figure>

The full reporting policy retained about **147 KiB** more linked code
and data than immediate abort, including ELF and debug information decoding.
That is material on small firmware even if a panic never occurs. Behavior
matters just as much. In this configuration C `abort()` and both Rust
reporting modes returned failure to the NuttX shell. Immediate Rust abort
emitted a processor trap. NuttX reported a hard fault and the shell stayed
unresponsive throughout the one-second observation after the fault.

NXRS defaults to immediate abort on NuttX and provides diagnostic builds.
An expected I/O failure belongs on the owner's regular recovery path.
For a deployed device, choose the panic policy together with watchdog,
supervision and peripheral recovery requirements. Verify those outcomes
with resources open on the actual board. [Build policies and SDK details](upstream-patchsets.md)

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
