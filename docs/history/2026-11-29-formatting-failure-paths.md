# Formatting, allocation and failure-path hardening

Recorded 29 November 2026 for
[issue #524](https://github.com/yongkyuns/nxrs/issues/524). This is a pinned
investigation and implementation record. The live requirement is owned by
[Embedded execution requirements](../architecture.md#embedded-execution-requirements),
with the detailed [memory and blocking contract](../concurrency-event-communication.md#memory-budgets-for-deadline-sensitive-work).

Reliable and predictable embedded behavior, high performance, and low latency
are non-negotiable. Implementation convenience must not weaken them. A modest
flash cost can be acceptable within a product budget; an unqualified heap,
stack, locking or output dependency still needs a decision and evidence.

## Scope and provenance

The initial investigation followed the full Motion Tracker compact-logging
pilot in [PR #519](https://github.com/yongkyuns/nxrs/pull/519). Its immutable
[report](https://github.com/yongkyuns/nxrs/blob/4d1bdeaafd7864ad942578d416c007dfb78a6d41/tests/logging-pilot/README.md)
and [results](https://github.com/yongkyuns/nxrs/blob/4d1bdeaafd7864ad942578d416c007dfb78a6d41/tests/logging-pilot/results.json)
preserve that separate experiment. The compact adapter is not part of this
hardening change.

| Input | Identity |
| --- | --- |
| Original pilot head | `4d1bdeaafd7864ad942578d416c007dfb78a6d41` |
| Hardening baseline | Main `837934d86f51bde87f5fe74d02537604d2929cd8` |
| Complete product | `motion-tracker`, `m5stack-cores3-stamp-catm` |
| Target SDK | `esp-1.100.0.0`; Rust commit `860c29730837cf4d09ed05567438603730388d2a` |
| NuttX | `4268617f28ad0ed7e900a081ea1b33c9347458b3` |
| NuttX apps | `3c772ea35b9245972e18999828f7b533e6fc57cc` |
| ESP HAL | `b90b1837cb5ad24747deb4c895246037cc206ce5` |
| Build policy | Workspace size optimization, Motion Tracker `opt-level = 2`, fat LTO, retained INFO logging |
| Panic policy | `panic = "abort"`, trace-only backtraces enabled, immediate abort disabled |

The CoreS3 product inherits an explicit `trace-only-backtrace = true` from
[`m5stack-cores3-dual-imu`](../../platform/nuttx/esp32s3/cores3/profiles/m5stack-cores3-dual-imu.toml).
That preserves panic reporting. The generic build frontend defaults to
immediate abort when the profile has not requested reporting. These are
different effective configurations; this hardening preserves the product's
existing selection. See [build policy](../build-system.md#native-qualification-settings).

## Findings

### F1: formatting and error ownership are separate allocation decisions

`format_args!` constructs borrowed formatting arguments. Writing them to a
fixed `core::fmt::Write` sink need not allocate output storage. `format!`
constructs a `String`; `io::Error::other` creates a boxed custom error even for
a string literal. Avoiding the temporary `String` alone therefore does not
remove the allocation from `io::Error::other("failure")`.

The baseline watchdog arm/feed errors used `format!` inside `io::Error::other`.
Collector TLS errors followed the same pattern. Shutdown and disarm branches
also boxed static messages. These allocations occurred while constructing
faults, before any logger chose whether or how to display them.

Evidence: baseline
[`health.rs`](https://github.com/yongkyuns/nxrs/blob/837934d86f51bde87f5fe74d02537604d2929cd8/app/motion-tracker/src/health.rs),
[`runtime.rs`](https://github.com/yongkyuns/nxrs/blob/837934d86f51bde87f5fe74d02537604d2929cd8/app/motion-tracker/src/runtime.rs),
[`collector/tls.rs`](https://github.com/yongkyuns/nxrs/blob/837934d86f51bde87f5fe74d02537604d2929cd8/service/telemetry/src/collector/tls.rs),
and the pinned SDK's `alloc/src/fmt.rs` and `alloc/src/io/error.rs`.

### F2: bounded output does not bound formatter or sink behavior

Argument evaluation and `Display`, `Debug` or `defmt::Format` implementations
execute ordinary code. They can allocate, block, recurse or panic. A fixed
destination bounds retained output, not all work needed to produce it. Buffer
exhaustion needs explicit handling; unwrapping a formatting error adds a panic
path. The baseline text logger formats into a fixed line, then uses the normal
stderr lock and output I/O. Its ordinary write errors are ignored; that does
not establish a bounded write duration.

For the baseline console deployment, NuttX's retained
[`uart_writev`/`uart_putxmitchar` path](https://github.com/apache/nuttx/blob/4268617f28ad0ed7e900a081ea1b33c9347458b3/drivers/serial/serial.c)
takes a transmit mutex and can wait on a semaphore for output capacity. The
blocking write path has no timeout. This is a native output dependency in
addition to Rust formatting and locking, requiring stalled-sink qualification.

The separate compact pilot similarly has task-context mutex/TLS dependencies.
Pinned source and type-layout accounting identify a 48-byte global heap request
and 12 bytes per participating task, excluding allocator headers and rounding.
These are not target runtime measurements. The encoder's fixed storage does
not qualify the adapter for panic, OOM or ISR use. See the linked pilot evidence
for its exact scope; do not transfer those numbers to the current hardening build.

### F3: abort-after-reporting retains panic-time dependencies

In the pinned std, `FormatStringPayload::fill` can format a dynamic panic
message into a `String`. The reporting path obtains the payload before calling
the hook. Replacing only the hook with a nonallocating implementation does not
remove that earlier allocation. A static string avoids that payload-formatting
allocation, but not the reporting path's other dependencies.

The default reporting path uses the panic-hook lock, backtrace lock,
thread-local panic state and output I/O. On this target, pthread-backed mutex
and OS TLS first use can allocate. Some TLS allocation goes through
`System.alloc` directly and is not observed by a Rust global allocator wrapper.
The first backtrace-style lookup also reads `RUST_BACKTRACE` through the
environment lock and copies a present value into owned storage. Even a literal
panic requesting a backtrace can therefore encounter allocation before rendering.
Default panic output uses its raw stderr path; it is not routed through the
Motion Tracker logger or necessarily the logger's public stderr lock.

Evidence in the pinned SDK: `std/src/panicking.rs`,
`std/src/sys/backtrace.rs`, `std/src/panic.rs::get_backtrace_style`,
`std/src/sys/env/unix.rs::getenv`, the pthread mutex and OS TLS implementations,
and `std/src/sys/stdio/unix.rs`. The native NuttX
[`abort()` implementation](https://github.com/apache/nuttx/blob/4268617f28ad0ed7e900a081ea1b33c9347458b3/libs/libc/stdlib/lib_abort.c)
calls `_exit(EXIT_FAILURE)`; this is not evidence of an MCU reset. The whole
fatal path, watchdog response and reset behavior remain separate qualification.

The current build tool's immediate mode uses `-C panic=immediate-abort`.
`core/src/panicking.rs::panic_fmt` then calls `core::intrinsics::abort` before
Rust reporting. This is distinct from the normal `panic=abort` runtime's
libc abort path. The immediate instruction's actual Xtensa lowering and native
exception outcome require a matching linked image and device observation;
do not assume it calls `_exit` or resets the MCU.

In `alloc/src/alloc.rs`, ordinary `handle_alloc_error` invokes the allocation
error handler and std OOM reporting. Immediate-abort mode instead selects its
literal panic and the abort intrinsic. Explicit `std::process::abort()` and
native assertions remain distinct paths; one termination test does not qualify
all of them.

The native syslog console channel is also distinct from Rust's raw FD2 panic
output. Its pinned
[`syslog_dev_force`](https://github.com/apache/nuttx/blob/4268617f28ad0ed7e900a081ea1b33c9347458b3/drivers/syslog/syslog_device.c)
callback returns without transmitting. The baseline product configuration has
no syslog interrupt buffer, RAMLOG or file channel, selects no board crashdump,
and sets `BOARD_RESET_ON_ASSERT=0`. Native emergency diagnostics cannot be
assumed to reach telemetry or survive reset. Qualification must cover diagnostic
loss as well as blocking; an unused early-debug helper is not evidence for the
active product path.

### F4: trace-only backtraces unnecessarily allocated a path

The pinned `std/src/sys/backtrace.rs::_print_fmt` obtained the working directory
before selecting its raw-PC rendering branch. That branch does not need file
paths. Unix `getcwd` in `std/src/sys/paths/unix.rs` starts with a 512-byte Vec
and can resize it. The original linked CoreS3 image retained the allocation,
`getcwd` and growth calls in `DisplayBacktrace::fmt`.

This is a reachable dependency when a backtrace is printed, not an allocation
on every ordinary log call. Removing it also does not remove the dynamic panic
payload, TLS, locks or native output dependencies described above.

### F5: allocation-free formatting can still use substantial stack

The original full-product ELF retained float formatter entry frames of
1,184 bytes for exact decimal formatting and 1,200 bytes for exact exponential
formatting. The pinned core formatter has a 1,024-byte temporary array on those
paths. These are individual Xtensa frame sizes decoded from the linked entry
instructions, not total call-chain demand or measured task high-water marks.

The compact pilot did not remove those formatter functions: nonlogging users
such as wire output and display labels can retain them. The pilot's selected
44 float helpers occupied the same 13,346 bytes in both images. That sum is not
a guaranteed removable logging overhead. Whole-product reachability and actual
stack measurements are required before claiming a saving.

## Focused hardening

Motion Tracker now retains its watchdog and runtime faults in a small typed
error boundary. The collector exposes `UploadError::Tls` and `UploadError::Io`
instead of formatting a TLS failure into a boxed I/O error. Existing I/O errors
are moved intact, retaining exposed raw OS codes and custom sources. Native
codes already collapsed by lower HALs are not reconstructed by this change.

The original primary operation failure still takes precedence over cleanup
failures. A successful operation returns its first applicable cleanup failure.
Quiescent shutdown attempts watchdog disarm; nonquiescent shutdown leaves it
armed. Secondary cleanup operations retain the existing diagnostic fidelity;
this is not a new aggregate error system. Cleanup messages avoid invoking an
arbitrary retained I/O cause's formatter before watchdog cleanup.

The watchdog arm attempt now precedes the reset-cause query and log. A real
arm failure skips both those diagnostics and the workload; unsupported hardware
keeps the existing optional-watchdog behavior. Logger installation and option
parsing still happen earlier and need separate startup-failure qualification.

The [std patch](../../upstream/rust-std/patches/0018-trace-only-backtrace-no-cwd.patch)
skips the working-directory lookup only for raw-address backtraces. Symbolized
diagnostics retain their path handling. Current SDK preparation and reuse must
carry the checked patch and source identity; the historical legacy SDK remains
outside this new qualification.

## Verification and product cost

The [machine-readable result](../../tests/nuttx-std/backtrace/hardening-results.json)
records source and artifact identities. The raw evidence preserves both ELF
files, images, maps, sections, selected disassembly, SDK/native receipts,
resolved configuration, commands and logs. These results cover the combined
typed-error, watchdog-ordering and std-backtrace changes, not an isolated change
to logging or a measurement of every failure path.

| Check | Result |
| --- | --- |
| First/repeated covered fault operations | 10 windows with zero calls to the Rust allocator, including allocation, reallocation, free and failed requests |
| Known allocating control | 1 allocation observed; the zero-call assertion rejects it |
| Motion Tracker unit tests | 21 passed, rerun after the watchdog ordering change |
| Telemetry tests | 23 unit, 3 collector recovery and 2 public-contract tests passed |
| SDK tests | 10 passed, including actual patch application, raw/symbolized/Miri selection, original-source failing control, stale/missing/altered receipt and source rejection |
| Shared-SDK frontend control | Old SDK rejected with the expected stale/unverified-backtrace error before target compilation |
| Full CoreS3 product | Both normal `cargo nxrs build` invocations passed; 135 ABI witnesses in each |
| Linked-image checks | Exact packaged payload, Xtensa windowed-stack guard and selected backtrace disassembly checks passed |

The [allocation witness](../../app/motion-tracker/tests/failure_paths.rs) reuses
the existing allocation probe and production watchdog supervisor. It preserves
the identity of a preexisting custom I/O source, verifies raw OS codes and TLS
causes, exercises bounded rendering failure, and checks stream reset without
reusing an incomplete frame or renewing a spent reporting interval. Original
boxed errors are created and destroyed outside their propagation windows.
No logger is installed in the watchdog witness. These limits are part of the
result, not proof of allocation-free native I/O or end-to-end recovery.

| Complete-product metric, bytes | Baseline | Hardened | Change |
| --- | ---: | ---: | ---: |
| Load-bearing flash sections | 894,640 | 895,176 | +536 |
| Static resident RAM, including IRAM | 160,140 | 160,140 | 0 |
| Packaged `nuttx.bin` | 1,006,624 | 1,006,744 | +120 |
| `runtime::track` entry frame | 3,984 | 3,984 | 0 |
| Communications `serve` entry frame | 7,040 | 7,040 | 0 |
| Raw-backtrace formatter entry frame | 160 | 128 | -32 |

The flash increase is 416 bytes of `.flash.text` and 120 bytes of
`.flash.rodata`; packaging alignment explains why the image-file increase is
smaller. No production worker, queue or dependency was added. The selected
float formatter frames remain 1,184/1,200/1,184 bytes. Frame values describe
individual functions, not measured peak task-stack use.

Both builds use the same effective profile, native configuration, optimization,
compiler and existing SDK patches, with exactly the reviewed backtrace source
patch added. The SDK prefixes have equal length and occur equally often in the
images, so retained absolute source paths do not contribute a path-length size
delta. The raw backtrace formatter shrinks from 400 to 181 symbol bytes and no
longer references the working-directory or Vec-capacity operations. Other
formatting, native allocation and panic-reporting dependencies remain.

Reproduce the focused host gates with the pinned host toolchain:

```sh
cargo test --locked -p nxrs-motion-tracker --test failure_paths
cargo test --locked -p nxrs-motion-tracker --lib
cargo test --locked -p nxrs-telemetry-service --features collector-tls
cargo test --locked -p nxrs-build --lib sdk::tests::
```

Build each pinned source state through `cargo nxrs build --app motion-tracker
--profile m5stack-cores3-stamp-catm --out <owned-output>`, using its matching
prepared SDK. See the [backtrace qualification guide](../../tests/nuttx-std/backtrace/README.md)
for the executable source and linked-image controls. Keep baseline and candidate
receipts and compare the realized settings before reporting a delta.

## Integration and console-admission follow-up

The size comparison above belongs to the original hardening commit
`5cca6886c5e65cd1e8ffddc3be5b37fdbae9541e` on baseline `837934d`. The subsequent
integration uses main `29b7abadd79ba0195c123c513cf6151856bb96ec`, including
the periodic-clock qualification and nonblocking USB telemetry changes from
PRs #520 and #522. Preserve the original result; a single integrated build
does not establish a new before/after size delta.

Windows CI exposed two fixture assumptions. The pinned Rust backtrace source
was converted to CRLF during checkout, while its upstream patch retained LF.
A fixture-specific `-text` attribute now preserves the original bytes. Strict
source hashes and patch application remain required. Main also supplies the
clock fixture correction: use instants representable by Windows `SystemTime`
while retaining sub-microsecond and pre-epoch normalization checks. The two
Cargo test commands now run in separate CI steps so a later successful command
cannot mask an earlier failure under PowerShell.

The next Windows run passed the patch-application and clock tests and exposed a
second SDK portability issue: Git could not open the extended-length path
returned by Rust's canonicalization. SDK verification now opens the file with
Rust and passes its
handle to `git hash-object --stdin`. This hashes the exact bytes without Git
path conversion or checkout filters. The shared-SDK test retains the source,
receipt, patch and containment checks and also rejects CRLF-converted source.
This follow-up changes the host build controller, not firmware runtime code.

The USB integration keeps the typed errors, cleanup precedence and watchdog
rules from this hardening change. Its configured console ring provides
nonblocking, whole-record admission for scalar writes. The console factory now
rejects a configured endpoint other than `/dev/console`; its existing native
adapter rejects a missing ring or a ring smaller than two bytes before setting
nonblocking mode. One ring byte is reserved, so two is the minimum for any
nonempty record. Each larger record must still fit after native line-ending
conversion, or the driver rejects it without admitting a partial record.

These configured-target failures use `InvalidInput`, preserving the distinct
unbound-provider `Unsupported` result used by the headless host fixture. The
other native errors and the caller's existing fallback policy are unchanged;
an actual ioctl `ENOTSUP` is still propagated as such. The
guard adds no descriptor, buffer, worker, queue, public API or native symbol.
CoreS3 already selects the 1,024-byte ring introduced by #522. Its size is not
an additional allocation introduced by this guard.

The focused controls compile and execute the actual console adapter and Rust
factory. They cover a missing, zero- and one-byte ring, valid two- and
1,024-byte rings, native error preservation, rejection of an existing
non-console device, and the distinct unbound result:

```sh
python -m unittest discover -s tests/host -p test_console_output.py -v
```

The [integration record](../../tests/nuttx-std/backtrace/hardening-integration-results.json)
keeps this follow-up's source identities, checks and target-build scope separate
from the original matched pair. The normal full-product build passed all 135
ABI witnesses and the linked windowed-stack guard. All 1,118 recorded product
and build-tool inputs remained unchanged during the build.

| Integrated product metric | Bytes |
| --- | ---: |
| Loaded firmware sections | 902,324 |
| Static resident RAM, including IRAM | 161,164 |
| Packaged `nuttx.bin` | 1,007,568 |
| Tracker entry frame | 4,896 |
| Communications entry frame | 7,040 |
| Raw-backtrace formatter entry frame | 128 |

These are totals for the integrated candidate before the RAM syslog follow-up
below. Its native inputs and
SDK prefix differ from the historical matched pair; the table does not isolate
the console guard's cost. Entry frames remain distinct from actual stack peaks.
Console admission does not qualify native
critical-section duration, physical output latency, ordinary `log` callbacks,
the direct stderr summary/error paths, or panic/OOM delivery. Ordinary logging
still used its existing stderr sink in that candidate; it had not been
redirected to the console writer.

## Production RAM syslog and telemetry follow-up

The stderr callback was a real integration gap. A bounded formatter and a
separately qualified console API did not connect ordinary product logs to the
requested NuttX system-log route. This follow-up selects the native RAM syslog
channel for the full CoreS3 product and drains it through the existing
communications owner. The current contract is owned by
[Motion Tracker](../../app/motion-tracker/README.md#system-logs-through-telemetry),
the [syslog HAL](../../hal/syslog/README.md), and the
[telemetry wire format](../../service/navigation/README.md#diagnostic-byte-stream).
The earlier measurements above remain historical evidence for their stated
configurations.

Final review also caught a flat-build restart issue before publication. Rust's
global logger survives task exit, so rejecting every installation failure would
reject a second tracker command, including a battery query followed by normal
tracking. The app now records successful ownership in one private atomic byte
and reuses its own native backend on later invocations. That backend owns no
task descriptor. The pinned `log` facade spins when competing initializers
meet its `INITIALIZING` state, so a Boolean ownership marker alone was
insufficient for overlapping app setup. The final one-byte state admits one
installer with a single compare-and-exchange; another app invocation returns
`WouldBlock` before entering sink or facade setup. Failed setup releases
admission. Unknown preinstalled loggers remain rejected. First registration
retains the facade's setup allocation and requires no concurrent foreign
installer; this is not a claim that the global logging API is wait-free.
Fresh-process host controls execute
the actual app setup, real logging facade and native adapter for own-backend
reuse, deterministic overlap and foreign-backend refusal. Both preceding linked
candidates and their exact source variants remain separately preserved; final
measurements include this correction.

### Route, ownership and overload

Rust `log` calls retain their fixed 256-byte line and enter `syslog_write` once.
Native C `syslog()` uses the same static RAMLOG channel. The product disables
console and other syslog destinations, dynamic channel registration, and the
separate interrupt buffer. It keeps `/dev/console` for explicit USB telemetry,
the shell and interactive commands. Selected-native setup failures do not fall
back to stderr. Unbound host and qualification builds retain their previous
stderr route. Panic/OOM reporting remains a distinct path.

One native reader opens during setup. Its handle, drain allowance and chunk
sequence move with the existing telemetry endpoints and survive a joined
communications restart. A drain attempt reads at most 96 bytes, only after a
destination admits a frame. Attempts are at least 100 ms apart after completion;
preemption and long disconnection do not accumulate credit. Summaries, capture
and map work run before diagnostic admission. A negotiated authenticated BLE
peer has first choice, followed by an authenticated collector. Each chunk goes
to one destination.

The encoded chunk is at most 264 bytes and occupies the destination's existing
frame slot. There is no additional worker, stack reservation, log queue or
retained payload buffer. An accepted partial frame must finish before a later
summary can use that ordered stream. Its existing three-second deadline limits
retention; failure retires the connection and discards the frame rather than
replaying its suffix. This ordering does not prove physical BLE/TLS throughput
or isolation from diagnostic bandwidth.

The envelope preserves arbitrary bytes as hex. Its `seq` counts admitted
chunks; `lost:null` reports unknown native overwrite loss. RAMLOG can discard
the start of a line or UTF-8 sequence, and native C messages can interleave
between buffered writes. A receiver must not infer zero loss from contiguous
chunk sequences. The updated collector and iOS client parse diagnostic chunks
separately from sensor progress. A full iOS recording queue drops an optional
log chunk without terminating sensor recording; admitted logs still consume
shared queue capacity and bandwidth.

### Native buffer and allocation findings

The pinned driver stores an eight-byte header inside `RAMLOG_BUFSIZE` and
addresses its payload using naturally wrapping 32-bit head/tail counters.
Configuring 4,096 total bytes leaves a 4,088-byte payload, whose modulo mapping
changes discontinuously at counter wrap. The selected 4,104-byte reservation
leaves a power-of-two 4,096-byte payload. The
[actual-driver control](../../tests/host/test_ramlog_buffer.py) reproduces the
bad-size case and verifies continuity for an existing reader with the selected
size. This is not a claim that reopening a reader after wrap reconstructs all
previous history.

The first actual native write may clear the whole ring. `sink()` deliberately
writes a short startup marker, putting that clear in setup before ordinary
application logging. Zero-length dispatcher writes do not reach RAMLOG and
would not prime it. Earlier native boot logs may already have initialized it.

The ring and driver controls are static. Opening still allocates native
per-reader and VFS state, and the portable logger retains its existing boxed
backend. The source and native-driver witness distinguish those setup costs
from steady reads and writes. The HAL has no producer mutex; native ring
copies and reader notification use NuttX's critical section. The HAL limits
its own reader count to one, but independent native readers add traversal work.
Neither the copy caps nor zero Rust allocator calls establish a worst-case
interrupt duration or a heap-free whole firmware.

### Verification and production cost

The [follow-up result record](../../tests/logging/ram-syslog-results.json)
keeps the matched complete-product comparison and source identities separate
from the earlier hardening and console-admission results. The baseline is
`e917566aa0e21b8f159c16e2ddc47417d68dcb15`; the comparison uses the same installed
target compiler, native pins, output path and normal production build frontend.

| Complete product metric | Baseline bytes | Final bytes | Change |
| --- | ---: | ---: | ---: |
| Loaded firmware sections | 902,324 | 906,304 | +3,980 |
| Static resident RAM, including IRAM | 161,164 | 165,292 | +4,128 |
| Packaged `nuttx.bin` | 1,007,568 | 1,007,976 | +408 |
| Tracker entry frame | 4,896 | 4,928 | +32 |
| Communications entry frame | 7,040 | 7,248 | +208 |
| Selected ordinary logger entry frame | 592 | 576 | -16 |
| Raw-backtrace formatter entry frame | 128 | 128 | 0 |

The flash change is the whole integration, including native RAMLOG, bounded
telemetry encoding/admission and app lifetime handling. It is not an isolated
`fmt` cost or a comparison against `defmt`. The packaged-image delta is smaller
because alignment padding changes. All six loaded sections match the final
image: 906,304 payload bytes, 101,584 zero alignment bytes and 88 structural
bytes account for the 1,007,976-byte file.

The 4,128-byte static-RAM increase includes the 4,104-byte ring, native controls,
two one-byte Rust admission/ownership states, removed console-channel state and
linker alignment. Native `g_sysdev` is 32 bytes. The 48-byte `g_ramlogfops` table
is mapped in flash; it is not additional SRAM. The existing communications task
keeps its 23 KiB stack reservation. The listed entry frames are compiler
reservations for individual functions, not complete call-chain requirements or
measured stack high water.

Runtime heap must be accounted separately. Constructor disassembly identifies
the existing communications `Arc<Mutex<Shared>>` request growing from 240 to
272 bytes, **+32 requested bytes in the same allocation**. Native RAMLOG requests
20 bytes per open reader. Conversely, removing the old console syslog path
removes its 80-byte device-object and 13-byte path-copy requests. RAMLOG inode
registration, VFS/descriptor storage, allocator headers and rounding still
matter; these figures do not establish the net live-heap delta or peak. Exact
individual Rust struct layouts were unavailable because this release disables
Rust DWARF; the Arc numbers come from actual allocation constants and adjacent
constructor code, not a guessed `size_of` result.

The selected native logger entry calls the raw byte adapter. Its 592-byte stderr
fallback remains linked because the C admission result is opaque to Rust's
optimizer; the linked admission function returns success and the actual single
native channel points to RAMLOG. This routes production calls correctly without
claiming that all stderr or formatting support disappeared. The earlier large
float formatter frames also remain.

The final normal build passed all 135 ABI witnesses, the linked stack guard and
exact image accounting. All 1,127 recorded product/build inputs remained
unchanged; their manifest is
`3a616f3cd178024647aa12473097b3ba6d755c92bcefba0e059d051d7b80e3db`.
Final ELF SHA-256 is
`c91eface7ab3a7f9c2f4352c84c9dd3c9c35e46fc93cc7dd567dd9c43f568798`;
image SHA-256 is
`45057c80c0529ef742282d65c0aae2dfc9c117629ed4c00c4eda1076e49d5bf4`.

Host checks cover the actual HAL and C admission adapter, the pinned native
RAMLOG implementation with fake OS edges, app rate/ownership policy, telemetry
framing, and collector parsing. First/repeated allocation windows include
positive controls. Native-driver controls cover setup allocation failure,
byte overwrite, counter wrap, empty reads and concurrent access. These are
behavioral witnesses, not target IRQ or latency measurements. The deterministic
iOS queue test requires the ordinary macOS CI environment.

## Settings-save and qualification follow-up

The next first-use audit found another allocating fault wrapper in
`motion-tracker::preferences`: an explicit settings failure used
`io::Error::other(format!(...))`. The settings HAL already supplies a small
typed cause. Returning the existing app error with `SettingsSave(settings::Error)`
retains that cause and the same diagnostic wording without constructing or
boxing a string. Default fallback, unsupported storage, explicit-only writes
and unchanged-value write suppression are preserved.

The [settings policy witness](../../tests/host/test_tracker_settings.py) compiles
the actual app function, interval codec and error types with injected storage.
The original function fails 16 first/repeated error windows, each making three
allocations and three deallocations. The final function passes all 50 policy
windows with zero Rust allocator calls; two controls retain the previous
allocating expression. The app's 26 library tests and 12 fault allocation
windows also pass. Native flash operations and real logger output remain
outside this host witness.

The [follow-up results](../../tests/logging/startup-fault-results.json) compare
the complete product against the frozen RAM syslog build at `217ed63b`.
Intervening qualification commit `4fe64398` changes no selected production
source. The same compiler, native inputs, profile and output path produce:

| Complete product metric | Before bytes | After bytes | Change |
| --- | ---: | ---: | ---: |
| Loaded firmware sections | 906,304 | 906,120 | -184 |
| Static resident RAM, including IRAM | 165,292 | 165,292 | 0 |
| Packaged image | 1,007,976 | 1,008,008 | +32 |

Flash code shrinks by 216 bytes and read-only data grows by 32 bytes. Alignment
accounts for the different packaged-image change. The selected tracker,
communications, logger and raw-backtrace entry frames are unchanged, as are
the 272-byte communications allocation request and 20-byte native reader
request. These are linked costs and attributed requests, not runtime heap
peaks, stack high water or latency measurements.

The broad build snapshot includes app integration tests. One such file had
only unrelated formatting restored after the build; its exact captured bytes,
final host-tested bytes and diff are retained separately. Target compiler
dependencies exclude that fixture. Both changed runtime files and all consumed
native/build inputs match the measured candidate; the evidence does not claim
that every current test-source byte equals the earlier build snapshot.

The [physical dropout procedure](../../tests/nuttx-std/tracker-hardware/README.md)
now looks for cellular transitions in retained RAM-syslog telemetry, not on
USB. The existing BLE bench polls summaries and does not request diagnostics.
Sensor continuity and TLS recovery can pass while PPP remains inconclusive;
missing or ambiguous `Retrying(LinkLost)` / `Online` evidence cannot establish
a PPP transition time. The tracing procedure also checks the completed
diagnostic configuration before concurrent shell commands. No physical-device
execution or deadline qualification is claimed by this follow-up.

## Integration with GNSS clock control

The settings comparison is preserved at `f17c2a6f`. Main then advanced to
`18dcbb1d`, adding GNSS UTC/PPS correlation and CoreS3 clock synchronization.
The integration retains those changes while keeping the UTC summary on the
selected logger. Clock shutdown returns `ClockStop(time_sync::Error)` through
the existing typed cleanup order. Every worker cleanup still runs before error
selection, and an existing work failure remains primary.

The combined CoreS3 profile selects both `time` and `syslog`, requires
`CLOCK_TIMEKEEPING` and `CLOCK_ADJTIME`, rejects `RTC_HIRES`, and preserves the
RAM-only syslog requirements. The [integration results](../../tests/logging/main-integration-results.json)
record a separate normal-frontend build. This adds clock functionality and
native configuration, so its combined size difference is not a measurement of
the settings fix or logging alone. The earlier matched pair remains unchanged.

The complete `motion-tracker / m5stack-cores3-stamp-catm` integration uses the
same installed compiler, native pins and output path. The intended profile
change adds clock timekeeping and adjustment; RAMLOG values are unchanged.

| Combined integration metric | Before bytes | After bytes | Change |
| --- | ---: | ---: | ---: |
| Loaded firmware sections | 906,120 | 929,072 | +22,952 |
| Static resident RAM, including IRAM | 165,292 | 165,340 | +48 |
| Packaged image | 1,008,008 | 1,008,664 | +656 |
| Existing 32-entry event ring allocation request | 256 | 1,024 | +768 |
| Tracker entry frame | 4,928 | 5,328 | +400 |

The larger clock event increases the existing channel's storage request. Its
60-byte control allocation, the 272-byte communications allocation and the
20-byte native log reader request are unchanged. The tracker and communications
stack reservations remain 16 KiB and 23 KiB; the larger entry frame consumes
more of the existing tracker stack. The communications, logger, raw-backtrace
and app-error formatter entry frames are unchanged. These attributed requests
and compiler frames do not measure whole-process heap usage or stack high water.
Every loaded ELF section matches the packaged image; image padding explains
why its size change differs from the loaded-code change.

The integrated host checks pass 122 library tests across the five affected
packages, including 27 Motion Tracker tests. All 50 actual-settings-policy
windows and 12 fault windows make zero Rust allocator calls; the latter now
include nested clock causes and a bounded integer-formatting case. The 26
profile tests, 96-package architecture check and 40 architecture regressions
also pass. These checks do not exercise native settings storage or diagnostic
output.

Clock cancellation remains an explicit qualification boundary.
`Controller::suspend()` marks local state suspended before asking the native
clock to cancel its adjustment. If cancellation returns an error, neither that
state nor worker quiescence establishes that the native adjustment stopped.
The typed error preserves the failure; successful native cancellation and its
timing require their own evidence.

## Remaining production qualification

The covered checks qualify fault construction, propagation, configured console
admission and the stated RAM syslog/telemetry behavior. They do not establish a
heap-free or bounded-latency firmware
as a whole.

| Remaining dependency | Required evidence or decision |
| --- | --- |
| Startup before watchdog arming | Exercise failures in logger installation and option parsing; define whether the required outcome is task exit or a bounded device reset. |
| Lazy TLS identity setup and native TLS session work | Account for first connection, authentication failure, reconnect, native allocator use and exhaustion behavior. |
| Existing owned I/O errors | A moved custom source may allocate when rendered or destroyed; audit the concrete source and lifetime where the operation has a deadline. |
| Ordinary log output | Measure native critical-section duration and application interference under producer load, additional native readers and full-ring overwrite; qualify capture/summary throughput with diagnostic BLE/TLS traffic and stalled links. |
| Panic/OOM reporting | Select and qualify production failure behavior, including payload creation, first-use TLS, hook/backtrace locks, output failure and native termination. Immediate abort is an existing alternative, not proof of reset. |
| Task stack and scheduling | Measure the complete failure/recovery call chain and high-water marks on the actual device under representative contention; linked frame sizes are only partial evidence. |
| Physical recovery | Verify watchdog, teardown, repeated transport failure and end-to-end deadlines on the production board. |

The target TLS/PPP emulator scenario was previously blocked before launch by
this environment's local socket restriction. That is not a passing runtime
result. Portable checks, ABI validation and a linked product image cannot
replace this missing runtime or physical-device evidence. Issue #524 remains
open until the required decisions and qualification are recorded.
