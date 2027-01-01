# NuttX heap and stack qualification

A Rust allocator counter can tell you what a Rust operation requested. It cannot show how much heap NuttX reclaimed, or how close a worker came to exhausting its stack. This qualification uses NuttX’s process filesystem diagnostics on a Cortex-M33/MPS2 image to measure those operating-system resources. [Rust allocator measurements](memory-qualification.md) cover the complementary application view.

## Retained crash reporting

A fatal failure can occur when normal logging, network output or the heap is
unusable. NuttX can retain a small record before panic notifiers, logging or
peer-CPU rendezvous, reset the system, and report the record through syslog at
boot. The CoreS3 Motion Tracker and CoreS3/Freenove Home Cam profiles select
this early board crashdump. The Pico 2 W qualification profile enables the
RP2350 backend and both cores.

The native recorder in `sched/misc/crashdump.c` shares fault classification,
checksums, commit ordering and boot reporting. The target supplies retained
storage, processor register capture, a write barrier and its native reset
reason. No heap allocation, formatted output, inter-core lock or recorder task
is required in the fault path. Each CPU owns an independent slot.

| Target | Retained storage per CPU | Contents |
| --- | ---: | --- |
| ESP32-S3 | 60 bytes of RTC SRAM | Cause, detail, PC, SP, full PID, task and source text, full checksum |
| RP2350 | 16 bytes of POWMAN scratch registers | Cause, detail, PC, SP, PID up to 65,534, 12-bit checksum |

RP2350 uses four 32-bit registers per core, consuming all eight POWMAN scratch
registers on a dual-core build. Ordinary SRAM is cleared by the boot ROM.
The watchdog's scratch registers and ROM boot controls remain available for
native use. The compact record reports larger or unavailable PIDs as `-1` and
omits task and source text. It retains the full requested allocation size and
execution addresses. The ESP32-S3 slot adds text and a full checksum in its
RTC SRAM extension. The shared recorder invalidates a slot before writing its
payload and commits the header last. The next boot verifies the checksum.

A second fault on the same CPU before reporting preserves the initiating
record. The first boot logs `Previous crash` at error severity. Later boots
log `Retained crash` as history until a subsequent fatal failure replaces that
CPU's record. This preserves context if a second reset discards RAMLOG before
delivery. The scheduler's stack-margin assertion retains its configured margin,
and an immediate Rust allocation failure retains the requested bytes. A Rust
panic records the Xtensa exception or the Cortex-M33 configurable fault status
and saved PC. For assertions with no saved exception registers, retain the
assertion caller address. Resolve addresses against the exact firmware ELF
with the target `addr2line`. Standard fallible allocation requests retain
their normal error contracts.

The RP2350 `SYSRESETREQ` register resets the requesting core. The native system
reset uses the watchdog's forced reset and the same reset-domain selection as
watchdog expiry to reset both processors. RP2350 SMP also requires the SRAM
MPU mapping on each core to make exclusive atomic operations visible to the
global monitor. NXRS backports the [NuttX SMP correction](https://github.com/apache/nuttx/pull/21092)
from upstream. The RP2350 interrupt initialization colors both interrupt
stacks on CPU 0 before IRQs are enabled or CPU 1 starts. This gives the
native interrupt-stack margin check valid unused-stack markers. See the [RP2350 datasheet](https://datasheets.raspberrypi.com/rp2350/rp2350-datasheet.pdf)
for the scratch registers and reset domains.

The hardware reset reason describes the most recent reset. An expiry that
resets the device before any handler executes supplies the native watchdog
reason. The software record may contain earlier history. Loss of the retained
power domain, simultaneous catastrophic faults and inaccessible retained
storage remain outside qualification. Stack-margin detection requires the
configured native margin check.

### Qualification

The [retained crash test](../tests/nuttx-std/resources/README.md#retained-crash-reporting-on-esp32-s3) checks fallible allocation, OOM, panic, abort, stack margin and reboot. Both ESP32-S3 and Cortex-M33 QEMU passed the software fault cases. Physical CoreS3 and Pico 2 W passed the dual-core fault and watchdog cases, retained history across ordinary resets, and resumed normal allocation. QEMU substitutes memory for the RP2350 retained registers and does not qualify its watchdog. Retain the exact ELF for symbolizing recorded addresses.

[Original measurements and test details](https://github.com/yongkyuns/nxrs/blob/27043c54e2ef9cc38ffc76109df01768967257d8/docs/nuttx-memory-qualification.md#qualification).

## Diagnostic builds

Add this to a flat NuttX product profile that uses the default allocator.
The option is off by default and is independent of the application.

```toml
[build]
diagnostics = true
# Optional: 32768 bytes by default; multiples of 4 from 4096 through 4194304.
diagnostics-trace-bytes = 65536
# Optional: 0 for task identity only, or 1..16 captured allocation frames.
diagnostics-heap-backtrace-depth = 4
```

The recorder is a fixed native buffer. Choose its size for the target's available
RAM and the duration/event density of the reproduction. Recording preserves the
start by default and stops admitting notes when full; explicit overwrite mode
can retain the tail instead. Neither mode guarantees a complete workload.
Without the backtrace-depth option, the target's existing allocator setting is
preserved. Captured frames add allocator metadata and work and require a working
target unwinder. These two options require `diagnostics = true`.

Diagnostic builds retain the final map, native debug symbols and C macro data
(`-g3`), and Rust line tables for host-side source resolution. The macro data lets
the stopped-target exporter verify the compiled stack coloration and context
layout without calling a target function. They also enable application markers and
select the existing `probe` implementation for consumed IMU/GNSS providers. These
providers record canonical device names with wake, drain, bus-transfer, or
read/parse/deliver work in task context. They add no recorder thread or heap
allocation per marker. A shared IRQ handler still does not establish which
attached sensor caused the interrupt. GNSS also records one
`gnss/<device>/fix_received` instant for each decoded fix report before consumer
delivery; this measures reports independently of read batches and does not
assert consumer acceptance or a valid navigation solution.

ESP32-S3 diagnostics use the 16 MHz shared SYSTIMER clock selected by
`CONFIG_ESP32S3_SYSTIMER_PERF=y`. The periodic timer counter supplies both
monotonic device time and diagnostic timestamps, so events on both CPUs share
one time axis. Native conversion has 62.5 ns nominal tick resolution. It needs
no software overflow watchdog within the continuous pre-wrap 52-bit counter
lifetime (about 8.9 years). Boot notes before timer initialization have time
zero. The product's CPU count remains in effect. Ordinary single-core builds
can still select the Xtensa cycle counter for compute measurements.

### Shared ESP32-S3 diagnostic clock

How much does a timestamp cost when both ESP32-S3 cores record events? The
native clock requests a fresh snapshot with one register write, waits for it
to become valid, and reads high-low-high to tolerate concurrent snapshots
across a low-word rollover. This keeps both cores on the same device clock
without a recorder worker or additional clock state.

On a physical CoreS3 at 240 MHz, measurements of the public `perf_gettime()`
API show the effect of the optimization.

| Read condition | Before | Current |
| --- | ---: | ---: |
| One core, median | 198 cycles | 168 cycles (0.70 µs) |
| Both cores, median | 216 cycles | 184 cycles (0.77 µs) |
| Both cores, 99th percentile | 245 cycles | 189 cycles (0.79 µs) |

The medians subtract the CCOUNT measurement bracket. The 99th percentile
includes it. A matched counter routine took 186 cycles with a read-modify-write,
168 with a direct write, and 156 with the routine inlined. IRAM placement had
the same isolated median, so the optimized implementation remains in flash.

The snapshot request and validity wait took 77 cycles, and the three counter
reads took 57 cycles. The ideal five-transaction APB floor is 30 CPU cycles at
80 MHz APB and 240 MHz CPU, before synchronization, ordering and instruction
costs. The measured stages total about 134 cycles. The optimized timer
functions add 60 linked instruction bytes with no new clock state.

Two physical builds ran 12 million timestamp reads across the five measured
variants, with no counter reversals and advancement checked against CCOUNT.
The optimized public API also passed 11,806 ordered handoffs between the cores
across an actual 32-bit low-word rollover. These counter microbenchmarks include
normal interrupt activity. Establishing a worst-case latency bound and the cost
of retaining full trace events requires separate measurements. The host
regression and two-core QEMU checks cover snapshot validity, rollover and
clock agreement.
[Change and physical validation (#633)](https://github.com/yongkyuns/nxrs/pull/633)
· [Native patch](upstream-patchsets.md#esp32-s3-periodic-clock-input).

### Capture a diagnostic trace

Motion Tracker's `esp32s3-qemu-tracker-diagnostics` fixture profile enables the
option. For physical CoreS3 builds, use `cores3-tracker-diagnostics`.
Diagnostic builds with the default NSH init allow background jobs, so you can
run the app with `&` and inspect live workers from the same console. Take a
baseline, then capture a short reproduction. Save the console output as text.

```text
cat /proc/meminfo
ps
cat /proc/<pid>/stack
trace mode -o +w +i +d
trace start
trace stop
trace dump
cat /proc/meminfo
```

Run the workload between `trace start` and `trace stop`. The default 32 KiB trace
buffer retains the earliest events with `-o`; use `+o` deliberately to retain
the newest events instead. Each `trace` invocation needs a 4 KiB task stack.
Keep `+d` for named device scopes. Use `-w -i` to preserve more heap history when investigating
allocations. A `requests <heap> <count>` row
in `/proc/meminfo` counts allocator entries since heap initialization, even
when tracing is stopped. It includes failed requests, retries, and backing
allocations within other allocator calls. Taking a snapshot can itself use OS
memory. A slot taken from an already reserved application pool does not enter
the OS allocator. Use the native request counters in a diagnostic SIL build to
check zero requests across an explicitly defined steady-state workload. Test
that a temporary allocation increments the counter, even when it is freed.
The [recorded navigation SIL regression](../tests/nuttx-std/tracker-sim/README.md#cortex-m33-stack-and-navigation-regression)
checks the acquisition and fusion tasks separately from diagnostic tasks that
use the same heap. The [full tracker replay](../tests/nuttx-std/tracker-sim/README.md#gnss-outage-with-ble-and-ppptls-in-qemu)
also attributes requests while the production application runs BLE, display,
PPP and TLS through a recorded outage and repeated reconnects. Keep connection
setup, steady operation and retirement in explicit measurement windows. Use
separate hardware or device-boundary simulations for peripherals absent from
the emulator.

```sh
python3 tools/nuttx-trace-to-perfetto.py console.txt diagnostic-trace.json \
  --elf target/build/<app-target>/nuttx/nuttx
```

Open the JSON in [Memory Explorer](../tools/memory-explorer/README.md) or
[Perfetto](https://ui.perfetto.dev/) to correlate heap requests and usage with
scheduler switches, IRQ handlers, and named application scopes. Supplying the
ELF resolves IRQ/caller addresses to function and file/line, records resolution
coverage, and binds the converted trace to that host ELF's SHA-256. Pass
`--addr2line /path/to/target-addr2line` if the tool is not discoverable. The host
ELF still needs to be the one actually flashed; conversion does not attest that.
The caller can be a libc wrapper such as `malloc`. New firmware emits identified
entry/return pairs for native allocator calls; a qualified single-recording
envelope lets the converter associate the actual returned pointer or failure
with its inputs. Raw console dumps and older entry-only firmware retain unknown
paired outcomes. In the viewer, **Failed calls** selects explicit failures;
`outcome:unknown` finds incomplete observations. See
[allocator call outcomes](../tools/memory-explorer/README.md#inspect-allocator-call-outcomes)
for the recording-identity requirement and nested-call accounting.
Separate heap events retain native operation observations and used-byte samples.

### ESP32-S3 radio allocation budgets

The shared `wifi-reservations.overlay.toml` enables
`ESP32S3_RADIO_BUFFER_POOLS`, native static TX buffers and one reserved DHCP
client for station profiles. Board profiles select the buffer counts to match
their workload. The driver allocates its static RX and TX packet buffers at
initialization, preserving the recurring RX slots for active traffic.
A shared fixed-slot
primitive provides aligned native storage, bounded acquisition and release,
and diagnostic occupancy counters. Each existing native owner controls its
slots. ESP event, timer and DHCP objects use their reservations throughout
their lifetimes. Wi-Fi and the Bluetooth controller may allocate unreserved
objects during controller initialization. After the Wi-Fi station starts
or the Bluetooth controller is enabled, their allocator callbacks reject
unreserved requests.
A reserved class always returns allocation failure on exhaustion. The WPA
crypto owner reserves the retained PSA key-slot table before the first
handshake, so its first use needs no shared heap allocation.

The original dynamic-TX qualification ran the normal Motion Tracker pipeline with
recorded sensor input, both cores, PSRAM, display, native BLE and three
WPA2 reconnects with DHCP. Native allocator requests are counted between
20 and 200 seconds, after startup. An independent Mac BLE peer verifies
full-rate Protobuf sequences.

| Native radio owner | Previous pools | Strict reservations |
| --- | ---: | ---: |
| Wi-Fi tasks | 93 | 0 |
| Bluetooth controller | 0 | 0 |
| ESP timer | 0 | 0 |

| Pool | Reserved slots × bytes | Peak occupied slots |
| --- | ---: | ---: |
| Wi-Fi messages | 9 × 32 | 7 |
| Wi-Fi management frames | 9 × 128 | 8 |
| Wi-Fi association objects | 10 × 512 | 9 |
| Wi-Fi receive buffers | 8 × 1,712 | 8 |
| WPA small crypto objects | 2 × 32 | 1 |
| WPA cipher contexts | 3 × 288 | 2 |
| WPA retained key-slot table | 1 × 704 | 1 |
| Bluetooth controller packets | 20 × 256 | 16 |
| ESP events | 4 × 64 | 1 |
| ESP timers | 25 × 32 | 20 |
| DHCP client state | 1 × 608 | 1 |

The table uses the largest measured peak, including startup trials.
The receive pool retains the driver's configured dynamic RX count.
The retained WPA key table and serialized DHCP client each have one slot.
The Wi-Fi management-frame and association pools each had one spare slot
at their highest observed startup occupancy. The slot storage totals
28,672 bytes.

Diagnostic builds can force the next eligible allocation through the
ordinary exhaustion branch while leaving live ownership intact. Physical
tests exercised every transient pool across two fault runs. An association
or DHCP allocation failure returns `ResourceExhausted` through the Wi-Fi
HAL after disconnect and address cleanup succeed. The owner can retry
without replacing the session. A lost ESP event returned a connection
timeout and the next association succeeded. The other Wi-Fi allocations
recovered through the existing native paths.

A Bluetooth controller packet failure can stall export. The BLE progress
deadline retires that session and permits a new authenticated connection.
NuttX reserves a TX queue and an aligned stack and starts one TX worker per
configured connection slot during Bluetooth host initialization. A worker
retains its link reference until Disconnection Complete, clears its queue
and parks for the next connection.
A blocked credit wait is woken on disconnection even when another link owns
all outstanding credits. Idle links do not hold a controller credit. This
keeps the existing worker count during export and moves task creation into
startup.

The CoreS3 Motion Tracker profile reserves 1,536 bytes for each of the
HCI command and connection TX workers and 2,304 bytes for the Bluetooth
controller task. These reservations recover 6,912 bytes of internal RAM
relative to three 4,096-byte stacks. The connection worker's static stack
reduces linked DRAM data plus BSS by 2,560 bytes in the matched production
build. The HCI and controller stacks account for the other 4,352 bytes
of native heap demand.

The reduced-stack diagnostic build enables stack coloration and the
256-byte scheduler stack guard. Current measured stack use and conservative
headroom, including the largest prior physical peaks, are shown below.

| Native task | Reserved | Usable | Guarded peak | Largest observed peak | Headroom at largest peak |
| --- | ---: | ---: | ---: | ---: | ---: |
| BT HCI TX | 1,536 | 1,272 | 912 | 912 | 28.3% |
| BT connection TX | 1,536 | 1,280 | 912 | 944 | 26.2% |
| Bluetooth controller | 2,304 | 2,048 | 1,184 | 1,424 | 30.5% |

The final CoreS3 guarded run completed three WPA2/DHCP reconnects, one
injected BLE controller packet failure with automatic reauthentication,
and two orderly BLE reconnects. The three healthy sessions delivered
16,331 contiguous samples per IMU at 99.5 Hz with zero fusion continuity
resets. No stack guard asserted. The measured operating window (seconds
20–200) recorded 2,488 heap requests, all from the diagnostic fixture,
with no omitted sites. Free SRAM and PSRAM were identical at the window
endpoints (74,824 and 8,100,272 bytes). The physical restart qualification
also checks the native BLE workers against its existing 15% minimum stack
headroom.

The native ESP32-S3 timer stack is selected through Kconfig
(`ESP_TIMER_TASK_STACK_SIZE`). The CoreS3 Motion Tracker profile and the
tracker coexistence SIL profile also select smaller native work-queue
stacks. The SDK adds 512 bytes of libc stack allowance to the timer
setting. The native kernel stack reservations recover a further
4,096 bytes of SRAM.

| Native task | Previous reservation | Current reservation | Usable | Live guarded peak | Headroom |
| --- | ---: | ---: | ---: | ---: | ---: |
| ESP timer | 4,608 | 2,560 | 2,288 | 992 | 56.6% |
| Low-priority work queue | 4,096 | 2,560 | 2,288 | 1,408 | 38.5% |
| High-priority work queue | 2,048 | 1,536 | 1,256 | 848 | 32.5% |

The physical guarded test used both real IMUs, GNSS, display, BLE and
WPA2/DHCP on both cores. It passed one injected BLE controller failure,
two orderly BLE reconnects and three WPA2 reconnects. The healthy
sessions delivered 101.5 Hz and 100.5 Hz IMU streams and 2 Hz GNSS
with contiguous sequences. No stack guard asserted. The 20–200-second
window recorded no product heap requests and no fusion continuity
resets. The device was stationary, and the SD card was unavailable.
The recorded GNSS-outage SIL run also passed with three PPP/TLS
reconnects, no dropped estimator inputs, and zero product-worker heap
requests during playback. HPWORK used 816 of 1,264 bytes and LPWORK
used 1,296 of 2,280 bytes. Kernel and user heap use after teardown
matched their warmed values. The physical restart qualification includes
the SDK timer and kernel work queues in its 15% stack headroom check.

Out-of-class diagnostic requests were rejected by the actual active Wi-Fi
and Bluetooth allocation callbacks. No pool path falls back to the shared
heap during active radio operation. The measurements qualify the selected
CoreS3 WPA2/BLE workload and the exercised failure paths. Allocation counters
also observe native calls outside these callbacks.

The radio callback regression exercises every request size through 2,048
bytes, initialization, cross-class resizing, exhaustion, release and
station/AP state transitions against the pinned NuttX adapter. The host
test covers both 8- and 32-slot RX configurations. The ESP32-S3 QEMU
test runs three start/stop cycles with the actual NuttX fixed-pool locks
and allocator request counters. It verifies that startup allocations are
counted and that runtime requests remain at zero. The QEMU Motion Tracker
tests also exercise the production BLE, PPP/TLS and
sensor code with native allocation tracing. The ESP32-S3 QEMU model lacks
Wi-Fi hardware, so physical association, traffic and recovery tests are
required to qualify its vendor driver.

With the shared static-TX configuration, the CoreS3 Motion Tracker
reserves 20,064 additional internal-RAM bytes compared with the previous
matched run. Free internal RAM (56,936 bytes) and PSRAM (8,096,400 bytes)
were unchanged between seconds 20 and 200. All 2,632 heap requests came
from the diagnostic fixture. Three Wi-Fi/DHCP reconnects, an injected
BLE controller packet failure and two orderly BLE reconnects passed,
with full-rate contiguous export in the healthy sessions. Camera and
other product memory budgets require their own qualification.

### Capture a measured window

Use `trace capture` when a short workload misses slow periodic activity such as
1 Hz GNSS updates. The diagnostic profile enables `SYSTEM_TRACE_CAPTURE` in the
existing native trace command. The command owns one bounded no-overwrite
recording and dumps it after stopping; it introduces no recorder worker, queue,
or continuous export loop. Memory snapshots remain separate observations.

Start the application in the background, keep the console log, and select the
events needed for the investigation:

```text
trace mode -o +w +i +d
trace capture 2 gnss-check-001
```

Use a fresh recording identifier for each run. The duration is an integer from
1 through 30 seconds; `trace capture 10 gnss-check-002` requests more cycles.
For lower-volume sensor scopes, use `trace mode -o -w -i +d`. The latter disables
switch and IRQ recording, so it cannot establish their timing or CPU usage.
Compiled heap and lifecycle observations can still consume buffer space.

The command reads its start after enabling the named `ram` recorder and its
end before disabling it. Both use `perf_gettime` and `perf_convert`, the same
clock path as native note timestamps. Short sleeps yield the trace task while
the application runs; elapsed source-clock time determines completion. Requested
sleep lengths are not measurement oracles. The frame retains requested duration,
actual bounds, stop reason, recording identity, effective filters, buffer capacity,
overflow, and dump completion. Quiet time at both edges remains part of the
viewer denominator. The converter excludes raw context notes outside the
measured interval before reconstructing pairs.

Capture refuses an already enabled recorder, an invalid or changing clock,
unsupported SMP, native watchdog instrumentation that bypasses the runtime
filter, or a build without robust pthread mutex support. Trace invocations are
serialized without waiting on a busy command; other raw note/control clients
must remain inactive throughout capture and dump. The command does not reset
the shared clock or acquire a second sensor. Normal interruption and error
paths disable recording and restore its prior disabled filter configuration
and overwrite preference. A forced task kill can leave recording enabled.
The command lock is recoverable after owner termination; use `trace stop`
before starting a fresh capture after a forced kill.
Keep other console writers quiet during the framed dump; interleaved or truncated
rows fail conversion instead of becoming misleading observations.

The default ring remains 32 KiB. A requested ten seconds is not a guarantee
that ten seconds of events fit. When it fills, the command preserves the retained
prefix, reports overflow, and returns failure. The raw dump can still be imported
as partial evidence, but normalized rates are unavailable. Choose a shorter
recording, fewer event categories, or a larger `diagnostics-trace-bytes` budget
within the target's available RAM, then repeat with a new recording identifier.
Reading this native ring does not reclaim its retained capacity; this command
does not provide continuous lossless streaming.

The [viewer guide](../tools/memory-explorer/README.md#record-several-sensor-cycles)
defines complete-call counts, semantic instants, full call duration, and clipped
overlap. Rates use the actual measured interval and require explicit no-loss
coverage. A boundary-censored call remains unknown even when all records in
the window were retained. These measurements describe instrumented execution;
physical clock accuracy and recorder overhead need board-specific evidence.
Use a matched ordinary image to measure production throughput.

The converter also accepts native watchdog events when a qualified producer
records them. They are excluded from the diagnostic preset because the pinned
native watchdog hooks bypass the runtime enabled filter. Enabling those hooks
manually can retain notes after `trace stop`.

Package each recording with `tools/memory-explorer/prepare_capture.py` and open
the resulting `session.json` in the viewer. Normal build receipts let the tool
find the linker map and select a bundled BSP memory layout automatically after
checking the ELF and configuration hashes. The layout catalog covers CoreS3,
ESP32-S3 DevKit/WROOM, Pico 2/2W, and the MPS2 QEMU fixture. It keeps external
memory mappings unknown when the build supplies only capacity. The BSP source
definitions and their provenance are checked in, so opening sessions works
offline. See [automatic board layouts](../tools/memory-explorer/README.md#automatic-board-layouts)
for selection, overrides, and source refresh.

Use a separate [recording tab](../tools/memory-explorer/README.md#keep-several-recordings-open)
for each run. Repeat `--session` or use **+ New** to keep a baseline and a
diagnostic capture open together. Each tab retains its own time axis, filters,
memory position, and validated evidence; switching tabs does not combine runs.

## What is measured

The MPS2 profile explicitly requires `CONFIG_FS_PROCFS=y` and
`CONFIG_STACK_COLORATION=y`, and keeps process/meminfo procfs entries enabled.

For both `std-demo` and `ao-stress`, the QEMU harness reads
`/proc/meminfo`:

1. before the first measured application lifecycle,
2. after one warm-up lifecycle,
3. after each of five checked lifecycles.

NuttX's meminfo implementation reports total, used, free, historical maximum
used, largest free block, used-block count and free-block count for each
ordinary registered heap. Reading meminfo also asks NuttX to reclaim delayed
frees before reporting the heap values.

The first application lifecycle is reported separately because one-time runtime
initialization may legitimately change the baseline. After warm-up, every
checked lifecycle must return `used` and `free` exactly to the warm baseline.
The largest free block may stay equal or improve, but may not shrink. This is a
strict repeated-lifecycle fragmentation/reclamation check; there is no arbitrary
byte tolerance.

## Active-object stack high-water

`ao-stress --stack-report` uses the unchanged workload and an observation-only
completion barrier. Each producer, worker and collector finishes its real
handler loop, then remains alive at the barrier. While every owner is paused,
the main task reads:

- `/proc/<pid>/status` for the NuttX task/thread name;
- `/proc/<pid>/stack` for `StackSize` and `StackUsed`.

NuttX stack coloration retains each owner's lifetime high-water use, so the
measurement happens after the workload without needing a sampling thread in the
hot path. The observer requires exactly the configured owner inventory and
rejects missing/duplicate owners, missing coloration data, zero sizes, or
`StackUsed > StackSize`.

Every detail is emitted as `NUTTX_STACK_RESULT` JSON followed by an independently
checked `NUTTX_STACK_SUMMARY`. The external harness validates all four scenarios
and five repeated runs, then records the worst observed owner usage.

The barrier exists only when `run_observed` is selected. Normal
`stress::run` uses no completion-ready channel/gate and the standard CLI path
is still executed twice in the same boot after the diagnostic cycles.

## Run

The existing firmware qualification invokes this automatically:

```sh
cargo nxrs build std_demo-mps2_an521_mock
cargo nxrs build ao_stress-mps2_an521_mock

python3 tests/host/run-std-apps-nuttx.py \
  --qemu "$(command -v qemu-system-arm)" \
  --app ao-stress \
  --image target/build/ao_stress-mps2_an521_mock/nuttx/nuttx \
  --log target/build/ao_stress-mps2_an521_mock/console.log
```

Parser and false-success controls run independently on the host:

```sh
python3 -m unittest discover -s tests/host -p test_nuttx_memory.py -v
```

## Interpretation limits

These values characterize the exact NuttX configuration and QEMU-executed
Cortex-M33 image. QEMU timing is not physical-MCU timing. Stack coloration
measures high-water bytes touched, not a proof that every future call path fits.
The heap lifecycle check can detect retained bytes or degradation of the largest
free block across the exercised cycles, but it is not a proof that arbitrary
future allocation patterns cannot fragment the heap.

The procfs reads themselves have implementation cost. Heap snapshots are taken
only after application termination and use the same command each time; stack
reads occur while owners are intentionally paused after their measured work.
None of these diagnostic observations is used as a throughput or latency
benchmark.

## Inspect addressed snapshots

[Memory Explorer](../tools/memory-explorer/README.md) opens the final ELF and GNU
map alongside addressed heap/task-stack observations in an egui viewer. Its
read-only GDB exporter records raw default-allocator chunk extents and stack
reservations. Unlike the procfs meminfo read above, it does not drain delayed
frees. Its **Stack usage** view separates usable reservation, admitted current
pointer depth, and a read-only coloration watermark at each checkpoint. Missing
or ambiguous measurements remain unknown, and sampled observations do not prove
maximum stack depth. It does not measure requested payload sizes, so keep using
this qualification for lifecycle reclamation and stack
high-water evidence.

The viewer plots per-heap usage and observed peaks across independently captured
lifecycle points, with unknown runtime state between them. A host ELF hash prevents accidental artifact mixing;
it does not verify the running device image or prove allocator quiescence.
The firmware overview can use named linker memory regions without a descriptor;
physical backing requires an explicit board layout. The tool's guide describes
capture prerequisites, file semantics, controls, and the remaining qualification
work in issue #442.

### Real QEMU capture witness

The [Memory Explorer capture test](../tools/memory-explorer/README.md#qualify-a-real-qemu-capture) compares exported heap chunk and task-stack bounds against an independent raw target-memory walk at NSH ready, entry and return. All three observations passed without changing captured metadata. Deferred frees were left untouched. This qualifies the QEMU exporter and import path for that image.

[Original measurements and test details](https://github.com/yongkyuns/nxrs/blob/27043c54e2ef9cc38ffc76109df01768967257d8/docs/nuttx-memory-qualification.md#real-qemu-capture-witness).

### QEMU timing witness

The QEMU timing checks compare scheduler and interrupt events with independent observations of the workload. Use the [Memory Explorer instructions](../tools/memory-explorer/README.md) to reproduce captures. QEMU timestamps establish event ordering and tooling behavior; physical timing requires a target measurement.

[Original measurements and test details](https://github.com/yongkyuns/nxrs/blob/27043c54e2ef9cc38ffc76109df01768967257d8/docs/nuttx-memory-qualification.md#qemu-timing-witness).

### Native allocator-call witness

The native allocator trace records allocation and release calls, including the caller, requested size and outcome. The independent QEMU fixture checks pairing of successful calls and lifetime reconstruction. Failed allocation, realloc and deferred release must remain explicit. See the [capture tooling](../tools/memory-explorer/README.md).

[Original measurements and test details](https://github.com/yongkyuns/nxrs/blob/27043c54e2ef9cc38ffc76109df01768967257d8/docs/nuttx-memory-qualification.md#native-allocator-call-witness).

### Allocator recorder cost

Allocation tracing consumes RAM for its bounded recorder and adds work to allocator calls. Match the image, recorder configuration and workload when comparing overhead. Use the original measurements below for the tested configurations; measure another target before applying these costs to it.

[Original measurements and test details](https://github.com/yongkyuns/nxrs/blob/27043c54e2ef9cc38ffc76109df01768967257d8/docs/nuttx-memory-qualification.md#allocator-recorder-cost).

### Multi-second capture witness

The extended capture verifies event and allocation continuity over multiple seconds and reports recorder loss. A truncated or overflowing trace cannot establish complete allocation ownership or peak usage.

[Original measurements and test details](https://github.com/yongkyuns/nxrs/blob/27043c54e2ef9cc38ffc76109df01768967257d8/docs/nuttx-memory-qualification.md#multi-second-capture-witness).

### Linked QEMU lifecycle witness

The linked capture combines independently observed lifecycle phases, exact image identity, scheduler trace and allocator records. Check the retained heap after workers join, distinguish observed peak from a reservation, and reject incomplete evidence. Reproduce from the [Memory Explorer guide](../tools/memory-explorer/README.md).

[Original measurements and test details](https://github.com/yongkyuns/nxrs/blob/27043c54e2ef9cc38ffc76109df01768967257d8/docs/nuttx-memory-qualification.md#linked-qemu-lifecycle-witness).

### Stopped stack-depth and coloration witness

The stopped snapshot distinguishes stack reservation, current stack pointer depth and high-water coloration. The independent QEMU checks compare these with raw task metadata. Missing coloration or ambiguous stack bounds remain unknown.

[Original measurements and test details](https://github.com/yongkyuns/nxrs/blob/27043c54e2ef9cc38ffc76109df01768967257d8/docs/nuttx-memory-qualification.md#stopped-stack-depth-and-coloration-witness).

### Isolated heap topology replay witness

The isolated heap replay checks chunk boundaries and allocator ownership against a stopped target snapshot. It validates reconstruction for the recorded allocator configuration; an event trace alone does not establish the physical topology of another heap.

[Original measurements and test details](https://github.com/yongkyuns/nxrs/blob/27043c54e2ef9cc38ffc76109df01768967257d8/docs/nuttx-memory-qualification.md#isolated-heap-topology-replay-witness).

## Flat-build pthread key patchset

The pinned NuttX submodule and fork are not modified. At build time,
`tools/apply-nuttx-patches.py` applies the ordered, ordinary unified diff in
`upstream/nuttx/patches/` to the freshly archived `$OUT/nuttx` copy. It checks
the patch against the exact source context, fails closed on a source mismatch
or repeat application, and writes `nuttx-patches.json` with the NuttX revision,
patch digest, and before/after digests of every changed file. When moving to a
newer NuttX version, either the patch still applies cleanly or the build stops
so its semantics can be reviewed; there is no fuzzy application. The same
series is applied to standalone matched C firmware, preserving the kernel
configuration comparison.

The opt-in `CONFIG_TLS_GLOBAL_KEYS` change uses an image-wide pthread key
namespace and destructor table in flat builds. Per-thread TLS values remain
per-thread. Rust std's key-based TLS guard defers `thread_cleanup` until a
later destructor pass, so the build also sets `CONFIG_TLS_DTOR_ITERATIONS=4`
and clears each TLS value immediately before invoking a real destructor.
Keys without destructors keep their values until all passes finish; Rust's
`CURRENT` handle must remain visible to the deferred cleanup guard. The
global key table therefore tracks whether a key is allocated separately
from its optional destructor. Key scope defaults group-local and destructor
passes default to one when left at the upstream default. Nxrs flat Rust std
builds require these settings. The global key limit is
`CONFIG_TLS_NELEM` for the whole image, which is appropriate for the cached
keys in this linked runtime but should be considered before upstreaming.

The [protected CoreS3 qualification](../tests/nuttx-std/imu-protected/README.md#rust-runtime-witness)
uses one direct-init Rust task group with group-local pthread keys and four
destructor passes. Its target runtime witness checks thread cleanup across
repeated worker starts and joins.

The host patch tests exercise application, provenance, source drift, and
reapplication. The MPS2 QEMU check remains the behavioral gate for destructor
execution and complete heap reclamation.

## Previous repeated-launch failure

The earlier repeated-launch investigation led to the flat-build pthread key correction above. Use the existing repeated-lifecycle fixture to detect regressions in thread cleanup and heap reclamation.

[Original measurements and test details](https://github.com/yongkyuns/nxrs/blob/27043c54e2ef9cc38ffc76109df01768967257d8/docs/nuttx-memory-qualification.md#previous-repeated-launch-failure).
