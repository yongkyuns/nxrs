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
and saved PC. Resolve addresses against the exact firmware ELF with the target
`addr2line`. Standard fallible allocation requests retain their normal error
contracts.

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

The [shared SIL fixture](../tests/nuttx-std/resources/README.md#retained-crash-reporting-on-esp32-s3)
executes an ordinary fallible allocation, infallible 8 MiB allocation, Rust panic,
explicit abort and corruption of the 256-byte margin through the scheduler.
It checks the recorded fields after each reboot and checks retained history at
the next ordinary reboot.

- Two-core ESP32-S3 QEMU passed all software faults after the shared recorder
  refactor. The matched fixture changed linked flash from 203,530 to 203,706
  bytes, with static RAM unchanged at 60,804 bytes. The record itself occupies
  120 bytes of RTC SRAM. Single-threaded TCG avoids the pinned emulator's
  parallel-translation warm-reset issue. Its hardware watchdog does not reset.
- Cortex-M33 MPS2 QEMU passed all four software faults and the fallible control
  on CPU 0 with the compact record, including a real undefined-instruction
  exception (`CFSR=65536`), aligned stack-margin corruption and retained history.
  The fixture substitutes a reserved 16-byte QEMU memory area for the POWMAN
  registers. Its kernel is single-core and its hardware watchdog is outside
  this test.
- Two physical CoreS3 runs with the preceding 64-byte-per-core implementation
  passed OOM on CPU 1, panic on CPU 0, stack-margin corruption on CPU 1, abort on
  CPU 0 and three-second MWDT0 expiry (reset reason 7). The recorded OOM
  survived an intervening USB reset (reason 21). The normal reboot preserved
  both last records and subsequent fallible allocations succeeded. The current
  shared implementation has passed SIL. Physical CoreS3 retesting of the new
  slot layout remains pending.
- Two complete physical Pico 2 W runs passed the fault suite with both cores
  enabled, a 256-byte margin, 2 KiB interrupt stacks and immediate-abort Rust
  policy. The 8 MiB OOM and stack-margin corruption ran on CPU 1. Panic
  (`CFSR=65536`) and explicit abort ran on CPU 0. Each forced hardware reset
  reported reason 2 and the expected compact record. An additional normal
  reboot preserved the OOM history. The three-second watchdog expiry reported
  reason 1 and preserved both preceding records. The final ordinary reboot
  retained the two records as history, and fallible allocations succeeded
  after every reset. The fixture image occupies 153,872 flash bytes and
  24,600 static RAM bytes. The retained slots occupy 32 bytes of POWMAN
  registers. During startup diagnosis the IRQ margin assertion exposed
  uncolored interrupt stacks. Initializing both stacks before IRQ delivery
  resolved the boot failure with the guard enabled. Earlier physical Pico 2 W
  watchdog expiry also reported `MainWatchdog` through `boot::reset_cause()` in
  the [peripheral tests](../tests/nuttx-std/peripherals/README.md).

A matched two-core Motion Tracker QEMU firmware build with BLE, cellular TLS,
display and navigation enabled used the current SDK and immediate-abort Rust
policy in both images. The initial early-record implementation changed the linked flash from
860,823 to 858,343 bytes and static resident RAM from 150,260 to 147,436 bytes,
including the original 128-byte RTC record. The packaged image shrank by 992 bytes.
The non-returning native callback reduces `_assert` from 926 to 96 linked
bytes and removes 864 bytes of unused register-dump storage. No application stack reservation or heap pool changes were needed.
A matched build with the shared recorder measured 858,519 linked flash bytes
and 147,428 static RAM bytes, a change of +176 and -8 bytes over the initial
implementation. The two-core BLE and PPP/TLS coexistence SIL test completed
43.43 seconds with gap-free export of both IMUs and GNSS through PPP loss and
collector reconnection. These are ELF and packaged-image measurements; they do
not measure stack peaks or fault latency on physical devices.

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
the OS allocator.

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

The [repeatable capture commands](../tools/memory-explorer/README.md#qualify-a-real-qemu-capture)
reuse the existing `std-demo` / `mps2-an521-mock` build. The
[harness](../tools/memory-explorer/tests/qualify_qemu.py) boots that exact ELF,
runs `std_demo --case channels`, and compares every exported chunk boundary and
state, plus represented stack bounds, with an independent raw target-memory
walk. Captured allocator/task metadata must remain unchanged across each export.
The [Rust import test](../tools/memory-explorer/tests/qemu_capture.rs) then checks
the real observations against those raw records, including per-arena accounting
and unknown state between points. That test is explicitly ignored unless its
evidence directory and exact ELF are supplied.

The initial witness used QEMU 10.0.13 and GDB 16.3 with ELF SHA-256
`c08b9a62c164948cb348bf85d546f1a96b66143ba18306722c739158f596435f`:

| Stopped point | Raw chunks | Represented task stacks |
| --- | ---: | ---: |
| NSH ready | 27 | 3 |
| `std_demo_main` entry | 32 | 4 |
| Return after the channels case | 35 | 3 |

The workload passed and all three raw/export comparisons found no change in the
captured metadata during export. These counts describe this image and run, not
fixed future acceptance thresholds. The final capture recorded four deferred
frees; the exporter leaves them untouched, so this is not a leak finding or a
replacement for the drained, repeated-lifecycle gate above. Coordinates `0`,
`1000000000`, and `2000000000` label observation order, not measured durations.
The entry capture precedes the channels workload and does not measure peak
allocation or worker-stack use. No physical backing map is inferred.

The [std-apps workflow](../.github/workflows/std-apps-self-hosted.yml) runs this
additional capture/import gate for its existing `std-demo` ARM build after the
ordinary lifecycle checks. Its firmware artifact retains the exact ELF/map,
capture and independent raw JSON, configuration, hashes, tool versions, and
logs. QEMU execution validates the adapter on this Cortex-M33 runtime proxy;
physical boards and other allocator configurations still require their own
qualification.

### QEMU timing witness

The stopped heap observations above retain their supplied ordering coordinates.
Measured scheduling intervals come from a separate, continuously running native
NuttX test, [memory-timing](../tests/nuttx-std/memory-timing/). It records native
noteram scheduler switches, IRQ entry/exit notes, nested application B/E markers,
and a round counter. A worker performs four semaphore-driven busy/sleep rounds;
capture stops before the test prints its buffered notes over UART. This test
qualifies the capture/conversion/import path using an actual Cortex-M33 QEMU
image. It is not an NXRS `std-demo` benchmark or a qualification of every board's
diagnostic clock. Production diagnostic configuration uses
[`[build] diagnostics = true`](#diagnostic-builds); the clock option below belongs
only to this native test fixture.

The initial admitted timing witness used QEMU 10.0.13, ARM GCC 14.2.1, and ELF
SHA-256 `613479a51d53b2ced2ba0589fee20e5086d2624fd2a1415866982b95b2782b7b`.
It used NuttX `2b5c0de5e933281c209f954a63b99cf10c132346` and Apps
`3c772ea35b9245972e18999828f7b533e6fc57cc`; these historical observations do
not qualify the newer NuttX source selected for current reproductions below.
Its source-clock observations ran from 20,057,500 to 55,574,900 ns. The converter
preserves that origin and presents a relative range of 0 to 35,517,400 ns.

| Observation | Initial witness |
| --- | ---: |
| Native scheduler switches | 17 |
| Native IRQ entries / exits | 34 / 34 |
| Native application marker records | 38 |
| Measured application / IRQ intervals | 17 / 34 |
| CPU / per-task residency intervals | 16 / 16 |
| Counter samples | 4 |
| Instant observations | 3 |
| Reported lost records | 0 |

These are recorded results, not fixed acceptance thresholds for emulator
interrupt counts or elapsed time. The
[ignored Rust gate](../tools/memory-explorer/tests/timing_qemu.rs) independently
parses the original UART note frame and compares every measured scheduler, IRQ,
and application endpoint, counter sample, and remaining note with the imported
timing model. It also requires the matching ELF, configuration and build receipt,
including the current fixture's source hashes. Ordinary host fixture tests do
not satisfy this gate.

The raw noteram dump has `complete=1`, no-overwrite mode, and no reported overflow.
The first and last scheduler boundaries lack one endpoint, so the converted
history correctly has `complete=false` and two unknown-duration markers. All
83 closed intervals have observed endpoints. CPU and per-task tracks describe
the same scheduled residency; IRQs and application scopes overlap them and must
not be added as disjoint CPU time. Application wall intervals can include
preemption or sleep.

#### Clock evidence and rejected attempts

The ARMv8-M
[perf backend](https://github.com/apache/nuttx/blob/2b5c0de5e933281c209f954a63b99cf10c132346/arch/arm/src/armv8-m/arm_perf.c)
used by the original witness reads DWT cycle-counter state. In the unmodified
local QEMU witness the counter stayed at zero; the native test rejected it. A
second qualification-only adapter
using SysTick-derived time advanced in task context but produced backward
timestamps at IRQ boundaries. Its raw failure evidence was retained and the
converter rejected it. Sorting, clamping, or debugger stop coordinates did not
replace those invalid timestamps.

The admitted adapter explicitly owns otherwise-unused CMSDK APB **timer1**, using
its secure address `0x50001000`. QEMU's
[Arm SSE mapping](https://github.com/qemu/qemu/blob/v10.0.13/hw/arm/armsse.c),
[AN521 MAINCLK](https://github.com/qemu/qemu/blob/v10.0.13/hw/arm/mps2-tz.c), and
[timer model](https://github.com/qemu/qemu/blob/v10.0.13/hw/timer/cmsdk-apb-timer.c)
establish the addressed peripheral and 20 MHz rate. The adapter checks the
peripheral ID and requires the timer to be stopped before taking ownership. It
enables a 32-bit free-running counter with interrupts disabled and resets the
epoch for each fixture invocation. The counter wraps after 214.7483648 seconds;
native success requires capture inside five seconds, and the host deadline is
capped at 120 seconds. No rollover correction or cross-capture clock alignment is
inferred. This is an emulator peripheral clock, not a physical CPU cycle cost.

The ordinary scheduler still uses SysTick. The pinned NuttX board configuration
assumes 32 MHz for that timer while QEMU AN521 supplies 20 MHz, so the fixture's
requested sleep lengths are not independent duration oracles. The trace displays
the intervals actually observed on the declared CMSDK clock. This adapter does
not alter the production board clock or establish a general MPS2 timing backend.

#### Reproduce from disposable pinned sources

Run from the repository root on a POSIX host with `arm-none-eabi-gcc`, ARM
binutils/newlib, `make`, `kconfig-conf`, `bison`, `flex`, `gperf`, and `genromfs`
installed and available on `PATH`. Use a QEMU release with the corrected MPS2 UART
wiring, as required by the ARM workflow. The initial witness used QEMU 10.0.13.
The helper reads the current [NuttX release pin](../upstream/nuttx/release.json)
and the repository's NuttX/Apps gitlinks. The release manifest must agree with
the NuttX gitlink, and each supplied tree must have that exact revision with
clean tracked sources. The current release is NuttX 13.1.1 at
`4268617f28ad0ed7e900a081ea1b33c9347458b3`; Apps remains
`3c772ea35b9245972e18999828f7b533e6fc57cc`. There is no arbitrary-revision override.

The following uses the checked-out pinned submodules as shared Git object stores.
It builds in disposable copies and leaves the submodule worktrees unchanged.
Keep the source repositories while the shared clones are in use. Use fresh
source/output directories for each replay; evidence directories are never
overwritten.

```sh
git submodule update --init external/nuttx external/nuttx-apps
timing_nuttx_revision="$(python3 -c 'import json; print(json.load(open("upstream/nuttx/release.json"))["revision"])')"
timing_apps_revision="$(git rev-parse :external/nuttx-apps)"
timing_sources="$PWD/target/memory-timing-sources"
timing_output="$PWD/target/memory-timing"
mkdir -p "$timing_sources" "$timing_output"
git clone --shared --no-checkout external/nuttx "$timing_sources/nuttx"
git clone --shared --no-checkout external/nuttx-apps "$timing_sources/apps"
git -C "$timing_sources/nuttx" checkout --detach "$timing_nuttx_revision"
git -C "$timing_sources/apps" checkout --detach "$timing_apps_revision"

python3 tools/memory-explorer/tests/build_timing_nuttx.py \
  --nuttx "$timing_sources/nuttx" --apps "$timing_sources/apps" \
  --output "$timing_output/build" --qemu-timer-clock
python3 tools/memory-explorer/tests/qualify_timing_qemu.py \
  --qemu "$(command -v qemu-system-arm)" \
  --image "$timing_output/build/nuttx" \
  --config "$timing_output/build/resolved.config" \
  --output "$timing_output/capture" --timeout 60
python3 tools/nuttx-trace-to-perfetto.py \
  "$timing_output/capture/console.log" "$timing_output/capture/timing.json" \
  --source qemu-mps2-an521 --elf "$timing_output/build/nuttx"
NXRS_MEMORY_TIMING_EVIDENCE="$timing_output/capture" \
NXRS_MEMORY_TIMING_ELF="$timing_output/build/nuttx" \
  cargo +1.100.0 test --locked -p nxrs-memory-explorer \
    --test timing_qemu -- --ignored --nocapture
```

The builder rejects tracked source changes and records untracked inputs,
including the installed fixture. It resolves normal NuttX Kconfig and checks
every requested effective setting, including disabled and numeric settings.
`build/` retains the ELF/map, resolved configuration, compiler identity, exact
link flags, fixture hashes, configuration checks, and source/clock receipts.
`capture/` retains the original UART log, QEMU invocation/version, matching
hashes, clock/loss/completeness observations, and converted timing JSON. ELF
hashes and timings can differ on a later build; each capture must match its own
exact ELF and receipts.

The ARM `std-demo` CI job runs this native witness after its existing heap and
board-projection gates. It reuses the installed cross compiler and QEMU, clones
the pristine pinned submodules, and retains the whole
`memory-timing/{build,capture}` evidence directory in the firmware artifact.
The native timing ELF and the separate Rust `std-demo` heap ELF have different
identities; they are separate observations and are not one synchronized runtime
history.

### Native allocator-call witness

The [allocator-call fixture](../tests/nuttx-std/heap-requests/requests_main.c)
exercises the production request/result instrumentation from patch `0148` on a
private default heap. Its independent observations describe inputs, actual
returned pointers, per-heap entry counts, call windows, and preserved payloads.
The fixture prints those rows after recording stops, so the oracle does not
obtain expected results from the note decoder.

The workload covers successful and failed allocation, alignment, nested backing
calls, realloc with a null input, zero-size requests, shrink, growth, movement,
and failure that preserves the original payload. Calls made before recording
starts and after it stops still increase the existing request counter but must
not appear in the note stream. The native header reports the actual request and
result record sizes; the build receipt inventories the recorder's linked
symbols and verifies its eight-byte boot-global ID counter.

The production path uses the existing bounded native note buffer. ID assignment
is a fixed operation under NuttX's global critical-section guard. Timestamp and
append use a local IRQ guard, leaving the allocator workload interruptible and
keeping the global guard outside note-driver callbacks. There is no new worker,
heap registry, per-call allocation, or allocator scan. ID saturation suppresses
correlated notes instead of reusing an ID; the per-heap request count continues.

The host-only tests compile the actual patched pinned allocator sources with
explicit native-header and synchronization fixtures. They cover runtime-filter
gaps, heap-address reuse, concurrent ID assignment, saturation, pool forwarding,
deferred reclamation, and the compile-disabled path. These tests do not qualify
SMP timing, pool occupancy, physical targets, or full target ABI behavior.

For the native witness, use disposable pristine NuttX/apps sources at the pins
declared in `build_timing_nuttx.py`. The builder refuses the normal repository
submodules, applies the exact production patch, records every changed source
hash, and validates the effective single-core MPS2/default-allocator settings.
Run from the repository root with a new output directory:

```sh
request_sources="$PWD/target/memory-timing-sources"
request_output="$PWD/target/allocator-call-evidence"
python3 tools/memory-explorer/tests/build_requests_nuttx.py \
  --nuttx "$request_sources/nuttx" --apps "$request_sources/apps" \
  --output "$request_output/build"
python3 tools/memory-explorer/tests/qualify_requests_qemu.py \
  --qemu "$(command -v qemu-system-arm)" \
  --build "$request_output/build/build.json" \
  --output "$request_output/capture"
NXRS_HEAP_REQUEST_BUILD="$request_output/build" \
NXRS_HEAP_REQUEST_EVIDENCE="$request_output/capture" \
  cargo +1.100.0 test --locked -p nxrs-memory-explorer \
    --test requests_qemu -- --ignored --nocapture
```

The capture assigns a fresh recording nonce and checks the matching native
BEGIN/END envelope. It independently matches request/result notes to the
fixture's rows, then converts the admitted trace for the viewer. Removing a
request edge, result edge, or entire pair must fail the independent oracle;
the viewer must preserve the surviving incomplete endpoint as unknown. The
request-count observation detects removal of a whole pair, which a pair matcher
alone could not detect.

The [Rust evidence gate](../tools/memory-explorer/tests/requests_qemu.rs) checks
the current patch, fixture, clock, ELF, and configuration receipts, independently
reads native UART rows, and compares them with imported timing events. The ARM
`std-demo` workflow runs this after retaining the ordinary timing, linked
lifecycle, and topology-replay witnesses. It keeps `heap-requests/{build,capture}`
with the firmware artifact, including raw logs and loss controls.

The arena and task-stack reservations belong to the qualification fixture. Named
recorder symbol sizes omit hook-site instructions, alignment, and shared helpers;
they are not a whole-firmware size delta. QEMU call intervals include native
allocation work and any preemption. A matched instrumented/ordinary physical
workload is still required to measure instrumentation overhead and stack
headroom. This witness establishes allocator-call outcomes, not continuous
product-heap topology or application allocation lifetimes.

### Allocator recorder cost

The [object comparison](../tools/memory-explorer/tests/measure_request_cost.py)
measures the existing entry-only recorder and the paired request/result recorder
with `MM_ALLOC_REQUEST_TRACE` enabled and compiled out. It compiles six complete
production translation units: malloc, memalign, realloc, the note driver, the RAM
note driver, and the procfs memory reporter. This includes allocator hook sites
that the linked-symbol inventory above cannot isolate.

The measurement uses the real pinned NuttX headers and a retained MPS2
allocator-witness configuration. It validates the prepared source against its
patch ledger, reconstructs each patch in a private overlay, and generates a
complete private `config.h` with NuttX's `mkconfig`. The heap-request application
is disabled in every variant; only the request-tracing setting changes between
each enabled/disabled pair. It does not modify or reconfigure the supplied
native tree. A changed dependency between compilations rejects the comparison.

The compiler policy is explicit and retained with the commands: little-endian
Thumb ARMv8-M/Cortex-M33, soft float, frame pointers, unwind tables, no LTO, and
either `-O0` or `-Os`. The optimization switch changes the compiler command;
it does not claim to reproduce an optimized firmware configuration or final
link. The layout witness is compiled separately and excluded from the six-unit
totals. Every report includes patch, configuration, dependency, compiler,
measurement-tool and object hashes, section categories, per-unit comparisons,
and GCC's per-function stack-usage records.

The 2026-11-27 measurement used ARM GCC 14.2.1 (`15:14.2.rel1-1`), NuttX
`2b5c0de5e933281c209f954a63b99cf10c132346`, entry-only NXRS revision
`604975b086d0dad5ac3a973190ebcb283b1c875e`, and paired revision
`4baa8d8fe73bb9418392b140478083462ba01528`. The paired patch SHA-256 is
`1daa7be805b529212db90996332b3cb7ddc0b91be88ea465dea46eec25bb2a21`.
For the six objects together, the enabled paired recorder adds the following
section bytes over the enabled entry-only recorder:

| Compiler optimization | Executable | Other read-only data | Unwind tables | Initialized data | NOBITS storage |
| --- | ---: | ---: | ---: | ---: | ---: |
| `-O0` | +1,090 | +120 | +148 | 0 | +8 |
| `-Os` | +594 | +106 | +52 | 0 | +8 |

Executable sections include literal pools. The eight-byte boot-global call ID
accounts for the NOBITS increase; it is already included in that column. Both
compile-disabled comparisons have zero section-size deltas and no recorder
symbols or references. This does not imply byte-identical object files or
remove the separately enabled generic NuttX tracing infrastructure.

The target layout witness gives the same storage sizes at both optimizations:

| Measured item | Tracing compiled out | Entry-only recorder | Paired recorder |
| --- | ---: | ---: | ---: |
| `sizeof(mm_heap_s)` | 1,020 B | 1,032 B | 1,032 B |
| Per-heap request-counter field | 0 | 8 B | 8 B |
| Boot-global call ID | 0 | 0 | 8 B |
| Request record, raw / ring-aligned | 0 | 32 / 32 B | 56 / 56 B |
| Result record, raw / ring-aligned | 0 | 0 | 40 / 40 B |
| Existing note-buffer reservation | 32,768 B | 32,768 B | 32,768 B |

The existing per-heap counter causes 12 bytes of structure growth on this ABI,
including padding. The paired recorder adds no further per-heap growth. Heap
instances may live outside these six objects, so this layout difference is
reported separately from their static sections. The ring is already included
in object storage totals and does not grow with the new recorder.

When both endpoints are admitted, one native call emits 96 bytes of request and
result notes, 64 bytes more than the earlier 32-byte entry. The fixed ring therefore
holds fewer calls under the same event mix. Nested allocator calls add their
own pairs, and other heap, scheduler, and application records consume space
too. Runtime filtering, loss, and recording boundaries can omit endpoints;
96 bytes is not a promise that every observed call has a complete pair. This
configuration has one note driver and no-overwrite recording. The existing
fixed record copies establish bounded record storage, not a timing bound for
all possible note-driver callbacks.

After the native allocator witness above has built, reuse the prepared product
source from a normal `cargo nxrs build std_demo-mps2_an521_mock`
invocation. The example below assumes that product was built with
`--out target/firmware/std-demo/mps2-an521-mock`. Run from the repository root
with ARM GCC and a host C compiler on `PATH`, using a new output directory for
each optimization:

```sh
request_firmware="$PWD/target/firmware/std-demo/mps2-an521-mock"
request_output="$PWD/target/allocator-call-evidence"
request_baseline=604975b086d0dad5ac3a973190ebcb283b1c875e
git fetch --no-tags --depth=1 origin "$request_baseline"
for optimization in O0 Os; do
  python3 tools/memory-explorer/tests/measure_request_cost.py \
    --nuttx-context "$request_firmware/nuttx" \
    --context-receipt "$request_firmware/nuttx-patches.json" \
    --config "$request_output/build/resolved.config" \
    --baseline-ref "$request_baseline" --candidate-ref HEAD \
    --optimization "$optimization" \
    --output "$request_output/cost-$optimization"
done
```

The command accepts a prepared context carrying either admitted recorder patch.
The explicit fetch makes the pinned baseline available in a shallow checkout.
The ARM `std-demo` CI job runs both comparisons after the native request gate
and retains `heap-requests/cost-{O0,Os}` in its firmware artifact. A comparison
failure preserves its commands and error receipt without replacing the native
capture or import result.

Object section totals are compile-output measurements. Final-link reachability,
section merging, alignment, veneers, and effects in other translation units can
change firmware costs; these totals are neither a linked-image delta nor an
upper bound. GCC's function frames exclude a complete call-chain analysis,
interrupt nesting and measured stack high-water. The fixed ring and record
sizes establish a storage budget for this configuration; a matched runtime
workload is still needed for instrumentation latency and target stack headroom.

### Multi-second capture witness

The [timed fixture](../tests/nuttx-std/timed-capture/timed_main.c) runs the
production `trace capture` builtin while an independent worker performs
simulated 1 Hz and 2 Hz operations. Each operation computes a checksum over
256 bytes, records a begin/end scope, and emits a separate `fix_received`
instant. These labels exercise the acquisition trace bridge; they do not
represent input from a physical GNSS receiver.

The fixture records an independent clock bracket around every marker and
prints those brackets and checksums after capture stops and the worker joins.
The qualifier decodes retained binary noteram records independently, compares
them with the command's ASCII dump, and requires one marker per corresponding
operation edge. The Rust gate compares imported timestamps, complete-call
durations, occurrence counts and rates with those native records. Quiet time
before and after the operations must remain in the measured denominator.

The three cases request two seconds, ten seconds, and a deliberately
overflowing two seconds. Complete cases require 2/4 and 10/20 operations from
the two sources respectively. The overflow case must fill the ring, preserve
its prefix, return a failing capture status, and make normalized rates
unavailable. A separate control kills a legacy `trace start` owner, observes
that recording is still enabled, then requires an actual `trace stop` command
to recover ownership and disable it before the measured capture.

This image uses the same dedicated 20 MHz QEMU timer described above, a 32 KiB
native note ring and a 4 KiB trace-task stack. Its additional 8 KiB worker stack
and bounded operation ledger belong only to the qualification fixture. The
production command uses the existing trace task and recorder. The fixture
resets its dedicated clock before each invocation; the production capture
command never resets it. There are no debugger stops during these windows.

The accepted QEMU 10.0.13 run used ELF SHA-256
`6b83934c93d277a6c06886a01a5bb44f59b2106f2eb89df0dd456f2cd9da2612`:

| Case | Actual window | 1 Hz / 2 Hz operations performed | Retained native bytes | Coverage |
| --- | ---: | ---: | ---: | --- |
| Requested 2 seconds | 2.025478500 s | 2 / 4 | 1,248 | Complete |
| Requested 10 seconds | 10.016933900 s | 10 / 20 | 6,240 | Complete |
| Overflow control | 2.021147900 s | 2 / 4 | 32,672 | Partial; rates unavailable |

Both complete cases retained every operation's begin, end and fix marker.
The ten-second recording normalized the two sources to 0.9983094727/s and
1.9966189454/s; its converted JSON was 11,029 bytes. These sizes describe this
sparse application-only workload. Enabling scheduler, IRQ or heap observations
can consume the same buffer much faster. In the overflow case the worker still
performed all six operations, but only six of their eighteen markers survived.

The killed-owner gate also exposed a native mutex reset-state mismatch in the
first command guard. Read-only GDB observations confirmed that consistency
repair left a reset semaphore that native try-lock rejected. The final command
recreates its private guard without waiting, inside the existing single-core
critical section; the unchanged native killed-owner scenario then passed.

After retaining earlier timing, replay, and allocator-call images, reuse their disposable
pinned source trees or create fresh ones as above. The builder checks the configured
Apps directory before mutation, applies the exact production Apps patch,
disables earlier qualification fixtures, performs a clean native build, and
restores the tracked Apps sources. It binds
the retained ELF and configuration to the patch, installed fixture, copied
bridge/clock source, and build helpers by hash.

If these trees were used for the allocator-call witness, first finish its
qualification and Rust gate, then restore its applied production patch. Fresh
pristine trees do not need this step:

```sh
request_patch="$PWD/upstream/nuttx/patches/0148-trace-heap-allocation-requests.patch"
git -C "$PWD/target/memory-timing-sources/nuttx" apply --reverse --check "$request_patch"
git -C "$PWD/target/memory-timing-sources/nuttx" apply --reverse "$request_patch"
```

```sh
timed_sources="$PWD/target/memory-timing-sources"
timed_output="$PWD/target/timed-capture"
python3 tools/memory-explorer/tests/build_timed_capture_nuttx.py \
  --nuttx "$timed_sources/nuttx" --apps "$timed_sources/apps" \
  --output "$timed_output/build"
python3 tools/memory-explorer/tests/qualify_timed_capture_qemu.py \
  --qemu "$(command -v qemu-system-arm)" \
  --build "$timed_output/build" --output "$timed_output/capture" --timeout 60
NXRS_TIMED_CAPTURE_BUILD="$timed_output/build" \
NXRS_TIMED_CAPTURE_EVIDENCE="$timed_output/capture" \
  cargo +1.100.0 test --locked -p nxrs-memory-explorer \
    --test timed_capture_qemu -- --ignored --nocapture
```

The ARM `std-demo` CI job runs these cases after the allocator-call witness and
recorder-cost matrices. It retains `timed-capture/{build,capture}` in its firmware
artifact. This qualifies
the native command, conversion and viewer model for the declared emulated
clock and workload. Physical GNSS behavior, board clock accuracy and production
instrumentation overhead require their own measurements.

### Linked QEMU lifecycle witness

The native timing fixture also supports a stopped-checkpoint mode that supplies
memory and timing from one firmware invocation. It qualifies the viewer's
[linked checkpoint navigation](../tools/memory-explorer/README.md#link-memory-checkpoints-to-timing),
including an actual free hole between live allocations. This mode retains the
ordinary continuously running timing witness above as a separate regression.

The [lifecycle harness](../tools/memory-explorer/tests/qualify_lifecycle_qemu.py)
starts the exact ELF in QEMU and supplies a fresh 128-bit recording nonce to
`memory_timing --checkpoints`. At each of four checkpoints, the single-core
fixture enters a native critical section, masks interrupts with PRIMASK, emits
`memory/checkpoint/<id>`, and reaches a hardware breakpoint. The admitted sole
note driver writes a fixed RAM ring and has no poll subscriber that could wake
another task. This preserves heap topology and task-stack reservations from the
marker to the debugger stop. A stack pointer sampled at that stop describes the
stopped instruction; it is not proof of the pointer's value at marker emission.

The debugger checks those conditions, independently decodes the last native note
from the ring, and compares raw allocator headers and task metadata before and
after the read-only exporter. The dedicated timer must remain unchanged while
stopped. After the workload finishes, the host requires the ring note's exact
marker, CPU, task, and timestamp to match the raw UART note. Only then does it
write a correlated snapshot. Original exporter observations remain in separate
`unbound-N.json` files, alongside the raw observations and note bytes.

The first qualified interior-hole run used QEMU 10.0.13, GDB 16.3, and ELF SHA-256
`77f86bbabdd4c829ecd1d97ea4b11b84539460a65fc270edf44edd8599716242`.
Its recording ID was `32c749812a07eafbe1f65ac4dcd4402e` and the trace source origin
was 20,655,250 ns. These are observations from that run, not future thresholds.

| Checkpoint | Source time (ns) | Raw chunks | Task stacks | Allocated chunk bytes |
| --- | ---: | ---: | ---: | ---: |
| Baseline | 21,290,100 | 37 | 4 | 21,528 |
| Three allocations | 27,382,900 | 40 | 4 | 87,208 |
| Middle allocation freed | 48,796,150 | 42 | 5 | 62,896 |
| Workload released | 84,967,650 | 40 | 4 | 30,032 |

The controlled requests are 16 KiB, 32 KiB, and 16 KiB. Each observed chunk has
48 bytes of allocator overhead. The three chunks occupy adjacent ranges
`[0x38012788, 0x380167b8)`, `[0x380167b8, 0x3801e7e8)`, and
`[0x3801e7e8, 0x38022818)`. At checkpoint 3, the middle range is explicitly free
and both neighboring allocation extents are unchanged. At checkpoint 4, all three
controlled payload ranges lie in observed free chunks. Thread creation and
retirement also affect the heap; the higher final total is not classified as a
leak. The gate checks addresses and states, not just the totals in this table.

The same recording contains 103 closed timing intervals, seven instants, and
four counter samples, with no reported record loss. Two scheduler boundaries
remain unknown-duration markers. Debugger stops pause the admitted peripheral
clock and perturb execution, so these intervals characterize this instrumented
QEMU run. They do not establish uninterrupted scheduling costs or physical-MCU
performance. Memory remains unknown between the four checkpoints; there is no
allocation-event replay or inferred lifetime continuity.

#### Capture and open the linked observations

First build the current native fixture using the disposable-source procedure
above. Keep `timing_sources` and `timing_output` set to those directories. Install
a Python-enabled `gdb-multiarch` and the pinned NuttX `pynuttx` dependencies as
required by the [memory capture prerequisites](../tools/memory-explorer/README.md#capture-a-nuttx-lifecycle-point).
Run from the repository root, using a new output directory:

```sh
lifecycle_output="$timing_output/lifecycle"
python3 tools/memory-explorer/tests/qualify_lifecycle_qemu.py \
  --qemu "$(command -v qemu-system-arm)" \
  --gdb "$(command -v gdb-multiarch)" \
  --image "$timing_output/build/nuttx" \
  --config "$timing_output/build/resolved.config" \
  --pynuttx "$timing_sources/nuttx/tools/pynuttx" \
  --output "$lifecycle_output"

NXRS_MEMORY_LIFECYCLE_EVIDENCE="$lifecycle_output" \
NXRS_MEMORY_LIFECYCLE_ELF="$timing_output/build/nuttx" \
  cargo +1.100.0 test --locked -p nxrs-memory-explorer \
    --test lifecycle_qemu -- --ignored --nocapture

NXRS_STACK_QEMU_BUILD="$timing_output/build" \
NXRS_STACK_QEMU_EVIDENCE="$lifecycle_output" \
  cargo +1.100.0 test --locked -p nxrs-memory-explorer \
    --test stack_qemu -- --ignored --nocapture

cargo run --locked -p nxrs-memory-explorer --features gui -- \
  --elf "$timing_output/build/nuttx" \
  --map "$timing_output/build/nuttx.map" \
  --layout tools/memory-explorer/layouts/mps2-an521-qemu.json \
  --snapshot "$lifecycle_output/capture-1.json" \
  --snapshot "$lifecycle_output/capture-2.json" \
  --snapshot "$lifecycle_output/capture-3.json" \
  --snapshot "$lifecycle_output/capture-4.json" \
  --trace "$lifecycle_output/timing.json" --view timing
```

Select checkpoint 3 and **Open captured memory**. Double-click its free middle
chunk to inspect the exact boundaries, then select **Show in timing** to return
to its measured marker. Select a time between checkpoints to inspect the
explicit evidence gap.

The [ignored Rust gate](../tools/memory-explorer/tests/lifecycle_qemu.rs) decodes
the saved native note bytes independently of the Python collector, parses the
UART markers, compares every chunk and represented stack, and checks the
ELF/configuration/current-fixture receipts. It also checks the exact interior
hole and final payload release. The ARM CI job reuses its native timing build
for this second invocation and retains `memory-timing/lifecycle/` beside the
ordinary timing capture. No production build switch, NuttX patch, or extra
firmware worker is introduced by the viewer's correlation support.

### Stopped stack-depth and coloration witness

The current native fixture retains C macro debug data with `-g3`. The read-only
exporter uses that exact ELF's architecture, coloration pattern and alignment
to admit a bounded scan. Its **Stack usage** view keeps three measurements
separate: the usable reservation, the live or saved stack-pointer depth, and the
coloration watermark over the declared scanned interval. Untouched scanned
bytes are not a guarantee that a future call fits. A stack pointer can reserve
bytes that have not been touched, so its current depth can exceed the watermark.

The MPS2 Cortex-M33 witness uses ELF SHA-256
`52fbaa759a720134c588066dd90560a32e0c4fd52b648c4d36f711e172948b36`.
Across four checkpoints it retains 17 task-stack observations: four live pointer
reads, 13 saved-context pointer reads, and 17 coloration scans. An independent
raw-memory oracle saves the stack bytes and saved register words, compares them
before and after export, and reconstructs each watermark in the
[Rust gate](../tools/memory-explorer/tests/stack_qemu.rs). The gate also checks the
exact ELF, resolved configuration, fixture inputs, and exporter/collector source
hashes. The ordinary lifecycle gate still checks native note correlation and
heap geometry on the same capture.

Current depth is measured at the debugger stop, with the current task's live
register distinguished from another task's saved context. Checkpoint and
scheduler instrumentation can contribute to both pointer depth and touched
bytes. To avoid duplicate stops on the same breakpoint instruction, the
qualification harness disables that breakpoint after capture, advances one
instruction with a checked PC change, then reenables it. This occurs after the
before/after read-only comparison; every expected checkpoint ID remains checked.

A legacy `-g` image is a separate negative control: its missing macro evidence
leaves measurements explicitly unavailable while reservations remain visible.
Unsupported architectures, ambiguous stopped contexts, unreadable target bytes,
and exhausted scan budgets similarly produce reasons, never zero-use results.
This witness qualifies the single-core MPS2/QEMU adapter. It does not qualify
physical targets, SMP capture, stack overflow detection, or intermediate stack
history. The pinned Xtensa coloration layout is covered by host fixtures; its
native target qualification remains open, and current SP stays unavailable.

Use the capture commands above with a fresh build and evidence directory, then
open **Stack usage** or replace `--view timing` with `--view stacks`. Select a task
to inspect exact pointer and scan addresses; **Open in memory** preserves its
reservation's interval on the memory canvas. Choose a time between checkpoints
to verify that stack measurements remain unknown there.

### Isolated heap topology replay witness

The [heap replay fixture](../tests/nuttx-std/heap-replay/replay_main.c) qualifies
ordered, committed chunk geometry for one fixed NuttX heap. It complements the
point observations above and leaves other heaps and task stacks unobserved.
The host contract and egui controls are documented in the
[memory explorer guide](../tools/memory-explorer/README.md#replay-one-heap).

The admitted configuration uses pinned NuttX
`2b5c0de5e933281c209f954a63b99cf10c132346`, one Cortex-M33 CPU in MPS2-AN521
QEMU, the flat default allocator, one region, and a single fixture owner. Pools,
SMP, interrupt-context mutation, heap extension, and heap lifecycle changes
during collection are outside this admission. The 20 MHz CMSDK clock resets
with each fixture invocation; the capture must stay below five source seconds.

The fixture uses a 64 KiB static arena. Link wrappers observe every admitted
`mm_lock` acquisition and `mm_unlock` release, including failed/no-op phases and
the temporary backing allocation inside `mm_memalign`. Each begin/commit probe
checks task context and native mutex ownership. Read-only GDB observations retain
raw header bytes under interrupt exclusion. Separate application safe points use
an independent raw walker after the public allocation operation returns.

Admission checks the actual final ELF branch destinations, including calls to
geometry helpers. It rejects direct lock calls that bypass the wrappers and
unexpected callers of the admitted helpers. Source/configuration hashes, a
strict target probe counter, transaction counters, and an independent UART
footer close the recording. The observer disables the probe breakpoint while
single-stepping past its entry; duplicate stops are rejected rather than
deduplicated by timestamp. No target function is called by the debugger.

The retained QEMU 10.0.13 / GDB 16.3 run uses ELF SHA-256
`aa44326577792359b3f89edcd2bf2dbd4a46337405658779ffda102a86fde0a6`, effective
configuration SHA-256
`70bdfda4e2c5b9c56be7d653c5c3b7b9dbc54aaeb146c7e88ae6d8de06b9b95e`, and recording
`ed2ec40d65493e4cd543ffd4f8549c45`.

| Observation | Measured result |
| --- | ---: |
| Committed allocator phases | 29 |
| Independent application safe points | 24 |
| Strictly ordered target probe stops | 84 |
| Source-clock coverage | 1,125,800–155,305,750 ns |
| Host capture elapsed time | 1.855069 s |
| Static fixture arena | 65,536 B |
| Allocator control prefix | 1,024 B |
| Journal chunk region, including both 48-byte guards | 64,512 B |
| Named linked fixture/clock storage | 65,636 B |
| Named linked fixture code | 2,996 B |
| Configured fixture task stack reservation | 8,192 B |
| Raw observations / journal / derived timing JSON | 181,211 / 53,210 / 21,697 B |

The code/storage counts sum named linked fixture symbols; they are not a
whole-firmware size delta and exclude linker padding. The stack number is a
reservation, not a measured high-water result. Host elapsed time and source
intervals describe this instrumented run. Debugger stops and wrapper execution
perturb it, so these numbers do not establish production allocation latency or
physical-MCU throughput.

The workload demonstrates splitting, an interior free hole, coalescing, realloc
shrink and in-place growth, realloc move and failure, aligned allocation's
intermediate state, pointer reuse, and delayed reclamation. Its final raw chunk
geometry matches the initial geometry. Deferred releases remain allocated until
the next actual reclamation. PID/backtrace fields written after unlock are not
used to invent application allocation identities or source ownership.

The retained `journal-loss-control.json` deliberately removes the real cancelling
allocation/free sequences 23 and 24 and their safe-point records from a copy of
the complete journal. Its equal endpoint geometry cannot hide the sequence gap.
The selected heap is unknown at source time **132,833,150 ns** and becomes known
again only at the full recovery checkpoint at **136,256,200 ns**, sequence 25.
This is an injected host-side negative control, not measured target data loss.

#### Build, capture, and inspect replay

Use the disposable pinned source trees from the timing instructions above.
Complete and retain the timing/checkpoint captures before reconfiguring those
trees for this separate native fixture:

```sh
python3 tools/memory-explorer/tests/build_replay_nuttx.py \
  --nuttx target/memory-timing-sources/nuttx \
  --apps target/memory-timing-sources/apps \
  --output target/heap-replay/build
python3 tools/memory-explorer/tests/qualify_replay_qemu.py \
  --qemu "$(command -v qemu-system-arm)" \
  --gdb "$(command -v gdb-multiarch)" \
  --build target/heap-replay/build/build.json \
  --output target/heap-replay/capture
NXRS_HEAP_REPLAY_BUILD="$PWD/target/heap-replay/build" \
NXRS_HEAP_REPLAY_EVIDENCE="$PWD/target/heap-replay/capture" \
  cargo test --locked -p nxrs-memory-explorer \
    --test replay_qemu -- --ignored --nocapture
cargo run --locked -p nxrs-memory-explorer --features gui -- \
  --elf target/heap-replay/build/nuttx \
  --map target/heap-replay/build/nuttx.map \
  --layout tools/memory-explorer/layouts/mps2-an521-qemu.json \
  --heap-journal target/heap-replay/capture/journal.json \
  --trace target/heap-replay/capture/timing.json --view memory
```

The derived timing file uses the same exact clock coordinates as the journal.
It shows instrumented mutation windows and committed/safe observations; it does
not add scheduler measurements. **Show in timing** links a covered heap coordinate
to that trace. A source time outside the imported trace clears its timing cursor
and disables the link. Select the loss-control journal to inspect missing
evidence and checkpoint recovery with the same physical address mapping.

The ARM std-demo workflow runs the collector and an independent Rust gate that
decodes retained raw headers and compares the imported geometry. Cross-platform
host tests exercise invalid replacements, sequence loss/order, equal-clock-tick
ambiguity, identity/configuration mismatches, physical aliases, and recovery.
The native viewer workflow also renders an explicitly synthetic heap journal.

This fixture adds no production allocator patch or worker. Continuous product
recording still requires a bounded recorder with qualified mutation coverage,
ordering, resource costs, loss detection, and recovery. Keep the product entry
point as `[build] diagnostics = true`; the existing request notes alone do not
supply that additional topology evidence. Track production qualification under
[#442](https://github.com/yongkyuns/nxrs/issues/442).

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

The [exact-head MPS2 run](https://github.com/yongkyuns/nxrs/actions/runs/36666402422)
passes host tests but fails the strict heap gate for both apps. After warm-up,
`std-demo` rises from 15,160 to 16,656 used bytes on the first checked launch;
`ao-stress` rises from 19,104 to 28,384 bytes. Further launches keep growing.
The assertions remain exact and have not been relaxed.

The failed-run `/proc/memdump` traces identify retained allocations in
`std::thread::Builder::spawn_unchecked_` (`Arc` thread handles) and Rust
thread-local initialization. In this flat NuttX image, Rust `std` caches a
`pthread_key_t` in an image-wide `LazyKey`; NuttX stores key destructors in
each task group's `task_info_s`. A later NSH launch makes a fresh task group
without recreating the cached key, so the Rust thread-cleanup destructor is
absent. That leaves a worker's current-thread handle and other TLS allocations
retained after join. The MPS2 diagnostic image enables NuttX backtraces and
Rust unwind tables to make these allocation sites visible; ordinary Pico 2
build flags are unchanged.

The product model of one Rust `main()` per MCU boot does not exercise this
relaunch mismatch. The exact repeated-launch gate remains unchanged; a larger
leak allowance or one-boot substitute would test a different contract.

Primary pinned NuttX implementation references:

- `fs/procfs/fs_procfsmeminfo.c` at the nxrs-pinned NuttX commit;
- `fs/procfs/fs_procfsproc.c` for `StackSize` / `StackUsed`;
- the nxrs MPS2 platform profile for coloration/procfs qualification.
