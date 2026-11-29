# NXRS logging format feasibility

This experiment compares retained production-style logs through NuttX SYSLOG,
direct typed `defmt`, and NuttX's native binary printf notes. It addresses two
separate questions: what formatting adds to linked firmware, and whether the
same useful messages can be decoded after passing through a native byte
capture. Probe-rs is a possible development reader; it is not required for
the production telemetry path.

The experiment is isolated under `tests/`. It does not change production log
levels, call sites, dependencies, telemetry ownership, or firmware defaults.

## Result and recommendation

Direct typed defmt is a viable way to keep useful Rust logs while moving their
text rendering to the telemetry receiver. In the actual ESP32-S3 fixture it
saves **1,292 flash bytes for the two-message scalar workload** and **14,820
flash bytes for the five-message rich workload**, compared with the existing
Rust formatter followed by native SYSLOG. Its tested adapter uses **248 more
bytes of static resident RAM** than the text variant, plus a lazy native mutex
allocation outside that metric.

The compact firmware boots, sends actual binary records through NuttX RAMLOG,
and decodes to the same useful messages with the upstream decoder. The rich
capture is **56 bytes versus 242 bytes** for the current formatted lines.
There is no physical probe requirement for this path. Probe-rs can be an
optional development reader when an RTT transport is selected.

The recommended production direction is direct typed defmt at Rust call sites,
with a bounded transport consumed by the existing telemetry owner, retained
firmware dictionaries, and explicit separation from native text records.
Bridging already formatted `log::Record` arguments does not obtain the same
formatting savings. Keep NuttX binary notes as a distinct tracing candidate:
the pinned general printf-note path has reproduced boundary problems and
additional native infrastructure costs.

These are measured fixture costs. Formatting routines are shared across call
sites: another retained use of the same formatter can prevent its removal.
The full Motion Tracker saving requires its own matched image comparison;
neither the per-message count nor this small image provides a linear estimate.

## Source and build identity

The measured fixture source is preserved in commit
`5e3a52eea40366e6b7457994d989188ae2ec3b00`. Its active source files match the
per-case recorded hashes. A later commit applies Rust source formatting and
documents this identity; the historical results refer to the preserved
measured source and exact ELF/capture pairs. A rebuilt firmware must use its
own dictionary, because source-span changes can affect defmt identities.

- NXRS base: `fdaef20450248c246ae74c5aebcb0fb9c1d5e5ab`.
- Pinned NuttX: `4268617f28ad0ed7e900a081ea1b33c9347458b3`.
- Pinned NuttX apps: `3c772ea35b9245972e18999828f7b533e6fc57cc`.
- Rust `log`: `0.4.35`; direct `defmt` and upstream decoder: `1.2.0`.
- ESP32-S3 QEMU fixture using NXRS's normal `cargo nxrs build` frontend,
  patched full `std`, release `z`, fat LTO, one codegen unit, and aborting
  panics. The final ELF retains symbols in every case so the dictionary can
  be inspected and used by the host decoder.

The inherited size policy records both `panic_immediate_abort=1` and
`trace_only_backtrace=1`; no separate panic-reporting policy was selected.
These are incremental whole-logger-and-adapter costs over a baseline that
already retains some formatting code and the native SYSLOG/libc formatter.

Every successful firmware build is collected before the next case replaces
the working output. Evidence includes the final ELF and images, native link
map, complete section/symbol listings, effective configuration, frontend
receipts, file hashes, and fixture source hashes. ELF file size is not the
flash metric: debug information and dictionary symbol names remain useful
host artifacts without necessarily being loaded onto the device.

## Matched workload

The scalar group emits the first two messages; the rich group emits all five:

```text
link online
seq=42 sat=12 rssi=-73 uptime=10000000001
lat=43.6426 hdop=0.85
state=Online { attempts: 3, registered: true }
tag=net-ready
```

Inputs cover `u32`, `u8`, `i32`, `u64`, `f64`, `f32`, an enum with fields, and
a runtime string. Rust inputs pass through `black_box`. The native-note
fixture uses volatile inputs and represents the enum through its fields.
The real upstream defmt decoder must reproduce the exact Rust message bodies.
The independent native-note decoder checks numeric values before presenting
the same human-readable content; a C variadic `double` promoted from `f32`
retains its original binary value and uses explicit display precision.

The text cases use the actual production `logging::install` formatter,
followed by a thin native-header `syslog(LOG_INFO, "%.*s", ...)` shim.
The compact cases call typed `defmt::info!` directly. They do not convert
`log::Record::args()` through `Display2Format` or `Debug2Format`; those adapters
continue to run Rust formatting on the device.

INFO logging is enabled in every active case. `DEFMT_LOG=trace` is explicit,
because upstream defmt otherwise enables only ERROR by default. The empty
control is used solely to calculate incremental cost, not proposed as a
production logging policy.

## Firmware comparison

| Target case | Loaded flash | Added flash over control | Static resident RAM | Captured log bytes |
| --- | ---: | ---: | ---: | ---: |
| Empty control | 165,466 B | — | 58,376 B | 0 B |
| Text + SYSLOG, scalar | 168,010 B | 2,544 B | 58,384 B | 96 B |
| Direct defmt, scalar | 166,718 B | 1,252 B | 58,632 B | 20 B |
| Text + SYSLOG, rich | 181,786 B | 16,320 B | 58,384 B | 242 B |
| Direct defmt, rich | 166,966 B | 1,500 B | 58,632 B | 56 B |
| Native printf notes, rich | 170,546 B | 5,080 B | 66,616 B | 250 B |

All six cases completed a normal native build and fresh QEMU invocation.
The native-note capture additionally contains an 80-byte fixture ABI witness,
excluded from its 250-byte log total. Its records carry task, timestamp,
instruction and format context that the other two captures do not carry in
the same representation. It saves 11,240 flash bytes against rich text in this
configuration, while adding 8,232 static RAM bytes and eight captured log bytes.

Adding the three rich records grows the text image by 13,776 bytes and the
compact image by 248 bytes. This adds floats, derived state formatting and a
dynamic string together; it is not an isolated float benchmark. The text-rich
symbol map retains Rust's Grisu shortest/exact conversion routines and its
cached-power table, consistent with the larger formatting footprint.

The target results and successful QEMU captures are preserved with exact
binary hashes. All cases retain the same 8192-byte SYSLOG
RAMLOG infrastructure and 16384-byte application stack request. Native notes
add their own 8192-byte NOTERAM ring; its cost belongs to that extra native
subsystem, not just its encoder.

The flash metric is the sum of allocated, stored ELF sections with ESP-IDF
padding aliases removed. Static resident RAM counts actual IRAM, initialized
DRAM, BSS and noinit once, excluding heap address gaps and duplicate aliases.
The existing `tests/rtos_harness/images.py` accounting is reused. Neither
metric measures runtime stack high-water, dynamic heap use or physical
latency. A merged image's padding can hide a real change in section bytes.

The compact adapter uses `std::sync::Mutex`. The pinned NuttX backend lazily
allocates its native mutex through `OnceBox` at first lock; that storage and
allocator overhead are outside the static RAM table. The host's zero allocator
count during record production does not establish zero target heap use.

The target transport reads the actual native RAMLOG and exports it as hex
over the fixture console. Hex is only the capture mechanism; wire byte
figures refer to decoded raw RAMLOG contents. Text and defmt are exercised
in separate images, with native prefix and newline transforms disabled.
This proves the tested byte path, not arbitrary SYSLOG channels or mixed
text/binary producers.

The raw-byte candidate also bypasses printf-style SYSLOG's priority and
`setlogmask` processing. Defmt's explicit compile-time filter preserves the
study records, and its dictionary retains their level; a production change
must deliberately specify any required runtime filtering semantics.

## Host controls

| Corpus | Existing formatted lines | Bodies plus newlines | Direct defmt stream | Allocator calls while producing records |
| --- | ---: | ---: | ---: | ---: |
| Scalar, 2 records | 96 B | 54 B | 20 B | 0 for both |
| Rich, 5 records | 242 B | 137 B | 56 B | 0 for both |

The text count includes `[INFO logging-study] ` on every line. Defmt carries
message identifiers and encoded arguments; severity and crate identity are
retained in its dictionary without repeating textual prefixes. File, line and
module locations require suitable Rust DWARF information and are not qualified
by these `debug=false` builds. Its
counts include rzCOBS framing and the initial separator, but no timestamp,
firmware identity or telemetry envelope. These are matched message contents,
not identical transport metadata. Even against unprefixed text, the samples
require fewer bytes with direct defmt.

The existing logger performs one allocation at installation and none during
these records. The cost under investigation is primarily formatting code,
loaded literals and execution, not a necessary heap allocation at each
`log::info!` call.

The host defmt witness also verifies whole-frame rejection on staging
overflow and capture exhaustion, successful later records, all 320 records
from four concurrent host threads, and resynchronization after one deliberately
malformed frame. These checks qualify that host implementation. They do not
qualify NuttX IRQ logging, SMP, task scheduling or native ring overflow.

All five defmt static formatting strings are present in the host ELF metadata
and absent from every `PT_LOAD` payload. The runtime `net-ready` string remains
loaded as a positive control. `.defmt` section length measures ID placeholders,
not the complete dictionary. A dictionary-less ELF is rejected; a different
valid dictionary cannot inherently be identified as wrong. Exported captures
must therefore be associated with the exact firmware identity and retained ELF.

## Native-note findings

The host probe executes the unchanged printf encoder from the pinned NuttX
source, with only scheduler and output-driver stubs. Ordinary numeric, float,
enum-field and dynamic-string values round-trip. Mutating a dynamic string
after emission does not alter its captured bytes.

The same source also exposes concrete obstacles to a general replacement:

- `%.*s` scans a string with `strlen` regardless of precision. A three-byte
  non-NUL source with precision three triggers an ASan stack over-read.
- A sufficiently long string produces a 256-byte record whose one-byte
  `nc_length` wraps to zero.
- The stripped-format no-argument macro supplies a zero type word, selecting
  the runtime format parser. Moving that format into nonloaded metadata would
  leave a runtime dereference of an inaccessible string.
- Under stripped type inference, an unknown-size string pointer is classified
  as an integer/pointer, rather than necessarily copied as a string.

The controls run under ASan and UBSan and preserve the failing diagnostics.
They establish behavior at this pin on the host ABI, not a general claim about
every NuttX version or every format.

The actual 32-bit NuttX run independently verifies all five messages and
their typed values. Native records occupy 39, 59, 55, 48 and 49 bytes, totaling
250. The measured ABI uses four-byte pointers, an eight-byte timestamp,
a data offset of 32 and a fixed length contribution of 39. Consequently each
record includes seven trailing bytes outside its application arguments.
All five captures contain nonzero values in that padding. The exact encoder
uses an uncleared stack buffer and accounts for structure tail padding in
its transmitted length, so these are unspecified stack bytes. The 250-byte
total includes 35 such bytes. This is an additional observed reason to qualify
and fix that path before using it for production telemetry.

`CONFIG_SYSLOG_TO_SCHED_NOTE` is C-header redirection. A Rust call to an extern
`syslog` symbol does not expand that macro. Forwarding an already formatted
Rust line through any native note API still pays the original Rust formatting
cost. The native target case therefore calls the note API with typed arguments
through a fixture-only native-header shim.

`DRIVERS_NOTE_STRIP_FORMAT` alone does not demonstrate removal from programmed
flash. At this pin the normal linker does not establish that result, and the
no-argument behavior requires additional handling. The first target comparison
keeps formats loaded and uses the native note API alongside normal SYSLOG.
NOTERAM's shared read callback retains both binary and ASCII rendering paths;
choosing binary reads is not itself a linker guarantee that native formatters
disappear.

See [the native-note report](nuttx-notes/README.md) for exact controls, source
references, layout-aware decoding, and the native ring's behavior.

## How this fits SYSLOG and probe-rs

Direct defmt separates encoding from transport. Its logger can put complete
binary frames into a bounded buffer consumed by the existing telemetry owner.
A development build can expose the same format through RTT for probe-rs.
The final native NuttX link must include `defmt.x`; a link argument on a Rust
static library is insufficient. Retain the matching unstripped ELF with each
firmware release.

The actual build exposed an additional NXRS integration requirement: the
intermediate Rust `ld -r --gc-sections` link can discard defmt's default
timestamp function before the final script aliases `_defmt_timestamp` to it.
The fixture's compact-only `build.rs` preserves the upstream default timestamp
and panic targets with two `--undefined` linker roots. Dictionary addresses
are still assigned only by the final `defmt.x` link. The frontend and its
validation gates are unchanged; the failed-link evidence is retained.

The first successfully linked compact image then failed to boot: the pinned
esptool 4.8.1 section-based packager included the nonallocated `.defmt` section
at address `0x1`. This required one further fixture-only linker adaptation:
give `.defmt` a zero output-section address, while its inner location counter
starts dictionary IDs at one. The ordinary ESP packager omits zero-address
sections. The final ELF retains the dictionary, and the normal frontend still
owns image creation. Boot and exact decoder checks validate the resulting
firmware; inspecting ELF allocation flags alone would have missed this failure.

The final compact packages were checked independently against their ELFs:
all 166,718 scalar and 166,966 rich allocated file-backed bytes are preserved,
including hidden flash mappings in the native simple-boot image. The metadata
does not become a load block, valid image checksums remain intact, and the
merged image preserves the package bytes. Static format strings remain in
the ELF dictionary but not in the loaded sections or native image.

The fixture's raw `syslog_write(ptr, len)` path avoids C-string truncation and
preserves binary bytes in the tested RAMLOG configuration. It is not equivalent
to calling printf-style `syslog` with a binary string. A production arrangement
still needs explicit separation or framing for native text, bounded retention
with a declared drop policy, and a firmware identity in the existing telemetry
envelope. RAMLOG overwrites bytes and its return count does not prove lossless
retention. No extra production worker is needed merely to encode logs.

The upstream `defmt-rtt` documentation says probe-rs selects blocking mode:
after a disconnected reader fills the ring, writing can stall indefinitely.
The nonblocking option avoids that particular wait, but appropriate NuttX
synchronization and a loss policy still need qualification. Its current
`drop-on-contention` feature is explicitly for bare-metal Cortex-M, not an RTOS
task model, and is not an ESP32-S3 solution.

The inspected probe-rs Xtensa memory-read implementation also uses halted
access and resumes a previously running core afterward. The reviewed snapshot
is `aa173183c01e57a94ce6e612d975fd9fe6872855`, with communication-interface blob
`f7c0facc6e104c3359ff0ccbc2c07bea69071187`. Consequently RTT polling on this target
must not be assumed to leave application timing unaffected. That is a source
finding, not a measured pause duration.

No physical debug probe or board was attached to this environment. This study
does not claim probe-rs/RTT hardware qualification, on-device cycle costs,
scheduling neutrality, radio telemetry throughput or a measured reduction in
the full Motion Tracker image. Those cannot be inferred from a small QEMU
fixture, even when the encoder and firmware are real.

## Reproduction and evidence

[Machine-readable results](results.json) contain every target row, image and
capture hashes, configuration identity, host controls, native ABI and the
verification summary. The evidence archive retains the exact ELF/capture pairs,
full receipts and failed-link/failed-boot investigations. The decoded message
content, captured byte counts and actual QEMU image hashes were reconciled
independently across all six frozen cases.

- [Production formatter control](text-host/README.md): allocation and byte
  checks using the existing logger.
- [Direct defmt witness](defmt-host/README.md): upstream encoder/decoder,
  metadata placement, bounded loss and host concurrency controls.
- [Native-note witness](nuttx-notes/README.md): exact pinned-source extraction,
  sanitizer controls and target decoder.
- `target/build.sh CASE OUT`: normal frontend build for `none`, `text-scalar`,
  `defmt-scalar`, `text-rich`, `defmt-rich` or `native-note-rich`.
- `target/collect.py --build OUT --case CASE --output EVIDENCE`: freeze exact
  linked artifacts, section accounting and receipts before another build.
- `target/capture.py --build OUT --case CASE --output EVIDENCE`: boot the actual
  image in the repository QEMU harness and verify the native capture.

The target commands require the repository's ESP32-S3 toolchain/QEMU environment
and a validated patched std SDK, as documented by the build frontend. The
decoder command is `logging-defmt-decode FINAL_ELF CAPTURE`, with the matching
final firmware ELF, not a partial Rust object or another variant's image.

### Completed verification

- Six normal frontend builds, each passing its 135 target ABI witnesses,
  followed by fresh QEMU execution and successful command exit.
- Exact text captures, upstream defmt decoding, and actual-ABI native-note
  decoding for the complete agreed workload.
- Identical effective native configuration for empty, text and defmt cases;
  identical std patch receipts for all six cases. Native notes use the
  explicitly recorded additional instrumentation/ring configuration.
- Active fixture source bytes match the hashes collected for each build.
- Independent final-ELF, ESP-image and dictionary checks for both compact cases.
- Host allocation, bounded-loss, concurrency, malformed-frame and native-note
  sanitizer controls described above.
- Repository architecture check: 89 packages. Architecture regression suite:
  40 tests passed.

A shared SDK cache disappeared during the experiment. Its replacement was
validated against all 4,194 recorded inputs: all 4,191 compiler/library/source
files matched, while three installer records differed only by installation
prefix. The standard-library patch receipt and compiler identity matched.
A repeated scalar compact control produced identical executable bytes,
section sizes and capture. Package differences were accounted for by native
build times, equivalent ROMFS serialization and the checksum. Those independent
comparisons are preserved with the evidence; later rows do not rely on an
assumed compiler substitution.

## Primary references

The copied `defmt.x` linker scripts derive from defmt 1.2.0, used under its MIT
license; see [the retained upstream license](LICENSE-defmt-MIT). The host copy
adds an `INSERT AFTER .comment` directive; the target copy changes the `.defmt`
output address to zero for the ESP packager while preserving nonzero IDs.
The native-note host probe extracts
source from the separately checked-out Apache-2.0 NuttX tree at runtime.

- [NXRS production formatter at the tested base](https://github.com/yongkyuns/nxrs/blob/fdaef20450248c246ae74c5aebcb0fb9c1d5e5ab/service/logging/src/facade.rs)
- [Defmt final-link and application setup](https://defmt.ferrous-systems.com/setup)
- [Defmt typed formats and uncompressed adapters](https://defmt.ferrous-systems.com/format)
- [Defmt logger contract](https://docs.rs/defmt/1.2.0/defmt/trait.Logger.html)
- [Upstream defmt-rtt blocking and synchronization](https://docs.rs/defmt-rtt/latest/src/defmt_rtt/lib.rs.html)
- [Reviewed probe-rs Xtensa memory access](https://github.com/probe-rs/probe-rs/blob/aa173183c01e57a94ce6e612d975fd9fe6872855/probe-rs/src/architecture/xtensa/communication_interface.rs)
