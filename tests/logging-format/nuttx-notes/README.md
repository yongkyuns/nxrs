# Pinned NuttX binary-note probe

NuttX's native note printf path can record numeric arguments without converting
them into text. It is worth comparing with `defmt`, but the NXRS-pinned
implementation needs qualification before it can replace general production
logging. This probe demonstrates working ordinary records and concrete boundary
problems using the actual encoder source.

## Reproduce

From the repository root, with a local NuttX checkout at
`4268617f28ad0ed7e900a081ea1b33c9347458b3`:

```sh
python3 tests/logging-format/nuttx-notes/run.py \
  --nuttx /absolute/path/to/nuttx \
  --out /absolute/path/to/note-evidence
```

Requirements: Python 3, Git, and GCC with AddressSanitizer and UndefinedBehaviorSanitizer.
The completed run used Debian GCC 14.2.0. The script checks the three consumed
source files against the pinned Git objects, extracts the unchanged
`sched_note_vprintf_ip` body and actual type/macros, and compiles them with minimal
host scheduler and capture-driver stubs. It does not modify the checkout.

The stubs admit one note driver, fix metadata, and copy emitted bytes into owned
storage. Python separately decodes numeric/string payloads and asserts their
known inputs. Captures, generated C, exact compilation command, source hashes,
sanitizer reports, and `results.json` are written to the output directory.

This is **host source-behavior evidence**. It does not execute the NuttX scheduler,
`/dev/note/ram`, the note ring, target ABI, or a telemetry connection. Host record byte
counts include 64-bit pointers and are not MCU bandwidth or firmware size results.
The task/CPU/time fields are fixture values, not measurements. LeakSanitizer is
disabled because the execution host is traced; ASan access checking and
nonrecovering UBSan remain enabled.

## Exercised behavior

The shared study workload retains all log messages:

```text
link online
seq=42 sat=12 rssi=-73 uptime=10000000001
lat=43.6426 hdop=0.85
state=Online { attempts: 3, registered: true }
tag=net-ready
```

The first two messages are the scalar group; all five form the rich group.
Native formatting represents the enum through its fields. The encoder preserves
the `u32`, promoted `u8`, `i32`, `u64`, `f64`, and `f32` promoted to a C variadic
`double`. The promoted `f32` remains `0.8500000238418579` as a numeric value;
rendering it as `0.85` is an explicit presentation precision.

Ordinary typed and format-parsed records decode correctly. `%s` copies a dynamic
NUL-terminated string: mutating the source afterward does not change the
captured bytes. A percent sign inside a string remains data.

The controls establish the following behavior at this revision:

| Control | Observed result | Consequence |
| --- | --- | --- |
| `%.*s`, precision 3, source `abcdef` | Captures the entire six-character source and NUL plus the precision integer | Precision limits eventual display, not source scanning/copying. |
| `%.*s`, precision 3, exactly three non-NUL source bytes | ASan catches a stack over-read inside `strlen` | A Rust byte slice cannot be passed to this note path merely by supplying precision. |
| 400-character NUL-terminated source | Encoder emits 256 bytes with `nc_length == 0` | A maximum-size note is not a valid self-describing record for the one-byte length field. |
| `DRIVERS_NOTE_STRIP_FORMAT` macro, no arguments | Compiles and records with type word zero | This selects the runtime format parser; the format still must be readable on device. |
| Type word zero with inaccessible format | Controlled child fails with ASan read fault | Moving every format into nonloaded metadata would break this path. |
| Unknown-size `const char *` under stripped type inference | Classified as an integer/pointer; literal string classified as string | A generic C shim cannot assume arbitrary dynamic strings are copied in stripped mode. |

The failing controls run as separate subprocesses and are expected failures.
They qualify these specific problems; they are not evidence that every native
format or every record boundary is safe. No upstream fix is included here.

## Integration facts from the pinned source

`CONFIG_SYSLOG_TO_SCHED_NOTE` redirects the C `syslog` macro to
`sched_note_printf`. The pinned libc build does not provide the normal `syslog`
function when this selection replaces `CONFIG_SYSLOG`. NXRS's existing Rust
`extern "C" syslog(...)` call therefore cannot opt in just by changing Kconfig.
A target-header bridge or explicit note entry point is required. Continuing to
feed an already formatted Rust line through `%s` would still incur Rust formatting
and transmit the complete text.

`DRIVERS_NOTE_STRIP_FORMAT` places C literals into `.printf_format` and encodes up
to 14 argument types. At this pin, no linker/build handling of `.printf_format`
appears in the NuttX tree. Selecting this option alone does not demonstrate that
strings disappear from programmed flash. The no-argument case above also needs
handling before making that section nonloaded. The default unstripped path keeps
format strings accessible and parses their specifiers on the device, while
deferring numeric-to-text conversion.

The native record includes task priority, CPU, PID, native `clock_t` timestamp,
instruction pointer, format address, tag, type word, and argument bytes. It has
no firmware identity or transport sequence number. Preserve the exact firmware
ELF and actual native layout/timebase with exported records. Dynamic source
pointers cannot be reconstructed from an ELF.

`note_isenabled_dump` applies per-driver enable/CPU/tag filters before serializing.
That is the scheduler-note filter contract, not ordinary `setlogmask`. Argument
expressions have already been evaluated before entering this C function.

The existing noteram driver uses a spinlock with interrupt save around whole
record insertion and copies into its bounded ring. In overwrite mode it evicts
whole old records until space is available; in no-overwrite mode it stops
accepting after overflow. The inspected path does not add a loss counter per
record. A single drainer is the simplest integration: the driver has shared read
position, and opening a descriptor resets it to the current tail.

The pinned driver registers `/dev/note/ram` and defaults to ASCII reads. Its
`NOTERAM_SETREADMODE` ioctl takes a pointer to an unsigned integer, not the mode
value directly:

```c
unsigned int mode = NOTERAM_MODE_READ_BINARY;
ioctl(fd, NOTERAM_SETREADMODE, (unsigned long)&mode);
```

Selecting binary reads does not by itself eliminate native formatters from flash:
the same driver read callback contains both binary and ASCII paths, including
native note-to-text conversion. Check the linked map.

The pinned `tools/parsetrace.py` does not match these native records: its printf
decoder expects separate seconds/nanoseconds, omits `npt_tag`, and identifies
printf notes with the older event number. A current decoder must use the actual
target layout and enum values. This probe obtains them from the compiled types;
its Python parser does not use the old tool.

## Minimal target experiment

Use the existing target qualification owner with a fixture-only C shim that
includes `<nuttx/sched_note.h>` and calls `sched_note_printf` with fixed literals
and actual scalar arguments. Enable `SCHED_INSTRUMENTATION`,
`SCHED_INSTRUMENTATION_DUMP`, `DRIVERS_NOTE`, and `DRIVERS_NOTERAM`, with the same
declared ring budget across variants. Disable unrelated scheduling, IRQ, heap,
and syscall traces for the logging-cost pair. First keep native SYSLOG unchanged
and call note APIs directly, so enabling note logging does not also change every
OS diagnostic site. Keep strip-format disabled in that first pair.

Read raw records in binary mode and decode them against the exact target ELF and
header-derived offsets. Establish overflow and whole-record behavior separately.
This experiment can reuse an existing owner; it needs no production worker or
new logging framework. A global SYSLOG redirection, stripped-format linker path,
or a general Rust macro adapter would each be a subsequent measured change.

The concrete fixture is `target.c`, with an additive `profile.conf`. It keeps the
common 8192-byte SYSLOG RAMLOG ring and adds an 8192-byte native note ring. This
extra ring and native driver infrastructure must be reported as additional path
cost, not as codec-only RAM. The scalar and rich emitters are separate functions
so unused rich callsites can be removed by normal section garbage collection.
`study_note_begin` opens the device, selects binary reads, clears it, and emits
an 80-byte ABI witness through the common study sink. `study_note_end` drains
whole native records. The ABI witness is fixture metadata and is excluded from
native-note wire byte totals.

Decode a captured console log against the exact ELF from that run:

```sh
python3 tests/logging-format/nuttx-notes/decode_target.py \
  --elf /absolute/path/to/nuttx \
  --serial /absolute/path/to/serial.log \
  --out /absolute/path/to/note-target-results.json
```

Alternatively, `--capture` accepts raw bytes including the ABI witness. This
standard-library-only decoder checks target endianness and pointer width, reads
native offsets and type IDs from the witness, resolves each format address from
allocated ELF sections, and independently verifies exact scalar, floating-point,
enum-field, and dynamic-string values. It accepts only this study's known
formats; it is not a general telemetry decoder. Zero records is the empty native
baseline, two is scalar, and five is rich.

## Completed target qualification

The normal NXRS `esp32s3-qemu-mock` target build and QEMU run completed with all
five messages preserved. The independent decoder checked final ELF SHA-256
`0d59193ffc5ced69dd2c9fc164bc6616ab974d4beb7d24e3bd86e476bdbfb70c` against its
captured bytes. The target is 32-bit little-endian with 4-byte pointers, 8-byte
`clock_t`, a 16-byte common header, and argument data beginning at offset 32.
The 330-byte capture SHA-256 is
`430c8c01bdbfdd878ab9269ade1d19f2b7c2d0199aee0b2561c222d91eca7ff3`.

| Record | Argument bytes | Total native bytes |
| --- | ---: | ---: |
| Static message | 0 | 39 |
| Integer fields | 20 | 59 |
| Floating-point fields | 16 | 55 |
| Enum fields | 9 | 48 |
| Dynamic string | 10 | 49 |
| **Total** | **55** | **250** |

The 330-byte test capture contains these 250 native bytes plus the separate
80-byte ABI witness. All five format pointers resolve to allocated
`.flash.rodata`; format strings remain in the programmed image in this profile.
The linked image also retains `lib_bsprintf` through the driver's ASCII read
support, even though the fixture requests binary reads.

The actual layout exposed another qualification issue without any additional
stress run: `sizeof(struct note_printf_s) - 1` is 39, whereas `npt_data` starts at
32. Every captured record therefore contains seven extra tail bytes beyond its
application arguments, and every one of the five observed tails contains
nonzero bytes. The encoder declares an
[uninitialized 256-byte stack buffer](https://github.com/apache/nuttx/blob/4268617f28ad0ed7e900a081ea1b33c9347458b3/drivers/note/note_driver.c#L1542)
and transmits a length calculated with
[`SIZEOF_NOTE_PRINTF(next)`](https://github.com/apache/nuttx/blob/4268617f28ad0ed7e900a081ea1b33c9347458b3/drivers/note/note_driver.c#L1796).
The [pinned layout and size macro](https://github.com/apache/nuttx/blob/4268617f28ad0ed7e900a081ea1b33c9347458b3/include/nuttx/sched_note.h#L470-L483)
include the structure's tail padding. The encoder does not clear those bytes.
They are unspecified padding, not part of the
application payload; production export needs to address this as well as the
string/bounds issues established by the host controls.

This target uses the normal NXRS patch stack on the pinned NuttX revision.
Patch `0148-trace-heap-allocation-requests.patch` changes the whole-file hashes of
the note files by adding separate heap request/result notes. Direct comparison
verified that the printf encoder body and the common/printf record structures
are unchanged. The printf encoder body SHA-256 is
`557d4db1343ba43950ca5a071e42e2e428344c28d6b9f9b4ed71f4d302237c82`.

The successful target run establishes this corpus's actual encoding, capture,
and decoding. It does not establish physical-device timing, runtime heap/stack
peaks, telemetry delivery, or arbitrary-format safety.

## Primary source references

- [Pinned note types, type inference, and macros](https://github.com/apache/nuttx/blob/4268617f28ad0ed7e900a081ea1b33c9347458b3/include/nuttx/sched_note.h)
- [Pinned note encoder and filters](https://github.com/apache/nuttx/blob/4268617f28ad0ed7e900a081ea1b33c9347458b3/drivers/note/note_driver.c)
- [Pinned noteram storage and read modes](https://github.com/apache/nuttx/blob/4268617f28ad0ed7e900a081ea1b33c9347458b3/drivers/note/noteram_driver.c)
- [Pinned SYSLOG macro redirection](https://github.com/apache/nuttx/blob/4268617f28ad0ed7e900a081ea1b33c9347458b3/include/syslog.h)
- [Pinned libc SYSLOG build selection](https://github.com/apache/nuttx/blob/4268617f28ad0ed7e900a081ea1b33c9347458b3/libs/libc/syslog/Make.defs)
- [Pinned note configuration](https://github.com/apache/nuttx/blob/4268617f28ad0ed7e900a081ea1b33c9347458b3/drivers/note/Kconfig)
- [Pinned decoder](https://github.com/apache/nuttx/blob/4268617f28ad0ed7e900a081ea1b33c9347458b3/tools/parsetrace.py)
- [NuttX task trace overview](https://nuttx.apache.org/docs/latest/debugging/tasktraceinternal.html)
