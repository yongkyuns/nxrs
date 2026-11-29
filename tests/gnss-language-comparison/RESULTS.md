# Qualified GNSS aiding comparison: Rust and C

The isolated aiding pipeline adds **4,868 bytes in C** and **11,476 bytes in
Rust** to their respective baselines. The measured incremental difference is
**6,608 bytes (6.453 KiB)** with the supported ESP32-S3/NuttX toolchains.
Both full implementations pass the same 61 target cases with identical logical
timestamps, I/O counts, outcomes and output hashes.

This establishes a concrete cost difference for these implementations. It does
not assign exactly 6,608 bytes of the production feature's increase to Rust:
production already retains some of the helpers newly linked in this isolated
app, and its integration code is outside this experiment.

## Measurement identity

- Measured commit: `cccb97f5549b42a88ec1d3e8057d54e96e2f1c00`.
- Measured tree: `2707d2212efdf37bcbf09c2e9c0d881db41443f7`.
- Production parent: `e2f6adc72df5044b6c2219feeff1be28158ff146`.
- [Successful workflow run](https://github.com/yongkyuns/nxrs/actions/runs/46316987993).
- [Complete evidence artifact](https://github.com/yongkyuns/nxrs/actions/runs/46316987993/artifacts/15332402306), 25,489,630 bytes.
- Artifact SHA-256: `f4a70e469e1f01c4fcba5c95b4e451e33a058a5d76c27509576060e0cee79c9a`.

This results record and the supplementary attribution calculation were added
after the successful run. They do not change the measured firmware sources.
Production PR #523 remains at its original head; no experimental C behavior or
optimization was adopted into production.

## Four final optimized images

All values below are bytes. The baseline controls retain the common fixture
runner and omit the aiding pipeline.

| Image | Linked flash | Resident static RAM | Unpadded binary length |
| --- | ---: | ---: | ---: |
| C baseline | 211,426 | 54,700 | 247,132 |
| C full | 216,294 | 54,700 | 247,124 |
| Rust baseline | 256,402 | 54,900 | 325,772 |
| Rust full | 267,878 | 54,900 | 326,588 |

| Comparison | Linked flash | Static RAM | Binary length |
| --- | ---: | ---: | ---: |
| C full minus C baseline | +4,868 | 0 | -8 |
| Rust full minus Rust baseline | +11,476 | 0 | +816 |
| **Rust pipeline increment minus C pipeline increment** | **+6,608** | **0** | **+824** |
| Rust baseline minus C baseline | +44,976 | +200 | +78,640 |
| Rust full minus C full | +51,584 | +200 | +79,464 |

The Rust pipeline increment is approximately 2.36 times the C increment for
this workload. The **44,976-byte fixed baseline difference** is a separate
quantity: it includes ordinary Rust startup and retained standard-library
support. It should not be charged again when adding a feature to existing Rust
firmware.

Linked flash uses the repository's ESP image accounting for allocated code,
constant data and initialized-data load images. Debug information, ELF symbol
tables and overlapping dummy sections are not counted as firmware payload.
Binary length also contains segment placement and padding. Here C's binary
gets eight bytes shorter while its allocated code/data grows by 4,868 bytes;
additional text fits in an existing segment gap. The Rust binary's +816 bytes
likewise does not represent its full +11,476-byte linked-flash cost.

## What was compared

Each implementation owns partial request/download I/O, one bounded payload,
CRC-protected predicted-cache save/reload, complete UBX validation, Gregorian
date and uncertainty arithmetic, fresh initial time, current-day selection,
Busy retention, paced partial writes, deadlines, cancellation, quarantine and
cleanup. The cache uses real target tmpfs.

Rust uses `std::io`, `std::fs`, a `Vec` payload owner and `Drop`. C uses POSIX
file operations, one zeroed allocation and explicit cleanup. Both use a common
C runner for scripted inputs, faults, logical time, byte capture and resource
observations. That runner contains no aiding parser, CRC, date-selection or
transaction policy. Both application entries pass their actual run/layout
callbacks through the same call boundary.

The concrete receiver profile is MGA1/UBX. TLS/provider HTTP/radio setup,
workers, cross-thread HAL mailboxes and ordinary NAV/PPS processing are outside
this scoped transaction. See [CONTRACT.md](CONTRACT.md) for the frozen rules.

Both images use the same native configuration, 16 KiB configured task stack,
command and native observation code. Rust target compilation uses size
optimization, fat LTO, one codegen unit and aborting panics, through the normal
`cargo nxrs build` frontend. C uses `-Os`; its pipeline is one translation unit.
The common C boundary is compiled without LTO in both paths.

Actual target versions are Rust **1.100.0-nightly** (`860c29730`, SDK
`1.100.0.0`) with **LLVM 23.1.2**, and **GCC 16.2.0**
(`esp-16.2.0_20261109`). This is a supported implementation/library/compiler
comparison, not a comparison using one common compiler backend.

## Exact attribution of the incremental gap

Executable function bodies are counted from ELF `STT_FUNC` ranges, deduplicating
identical-address aliases and rejecting overlapping ranges. Linker-map inputs
independently reconcile literal pools and text padding with final sections.

| Contribution | C full minus baseline | Rust full minus baseline | Rust minus C increments |
| --- | ---: | ---: | ---: |
| Named executable function bodies | +4,749 | +10,127 | +5,378 |
| Literal pools | +116 | +472 | +356 |
| Text padding | +11 | +61 | +50 |
| Text outside named function ranges | 0 | 0 | 0 |
| Read-only data | -8 | +816 | +824 |
| Other allocated loadable sections | 0 | 0 | 0 |
| **Total** | **+4,868** | **+11,476** | **+6,608** |

There is no unexplained incremental residual. Fixed text outside named function
ranges is retained explicitly in the calculation: 117 bytes in each C image
and 174 bytes in each Rust image, with zero growth within either pair.

The named-body difference has two principal locations. Application functions
and application-specific specializations grow by 7,791 bytes in Rust and
4,688 bytes in C, a 3,103-byte difference. Additional/net Rust library helpers
contribute 2,278 bytes. Native `fsync` adds 58 bytes to both; C's layout-reporting
body adds three bytes relative to its baseline.

These groups describe where bytes reside. Application bodies also contain
inlined standard-library behavior, checks, error paths and compiler choices;
they do not separate pure algorithm cost from unavoidable language cost.

| Rust helper category | Net named-body change |
| --- | ---: |
| Filesystem wrappers | +1,723 |
| Path/C-string conversion and cleanup | +336 |
| I/O error ownership and trait methods | +256 |
| Vec growth helper | +58 |
| Existing formatting reshaping | +17 |
| Existing thread-initialization reshaping | -110 |
| Existing bounds-panic helper reshaping | -2 |
| **Total** | **+2,278** |

The large panic/backtrace/formatting machinery already exists in the Rust
baseline. The full pipeline retains references to bounds/slice failure paths
inside its application code, but symbol sizes do not isolate the exact cost of
those checks. Read-only growth also includes lookup constants, source-location
metadata and filesystem/error text; it is not all logging or panic strings.

[attribution.py](attribution.py) reproduces this ledger with Python's standard
library. [attribution.json](attribution.json) retains input hashes, ordered
group definitions and all changed function ranges. To reproduce after
extracting the CI artifact:

```sh
python3 tests/gnss-language-comparison/attribution.py \
  --evidence /path/to/extracted-artifact/target \
  --out attribution.json
```

## Behavior and resource evidence

Both full target programs passed all 61 aiding cases. Both baseline controls
passed their baseline-specific oracle expectations. All four also passed the
host functional gate. Each target executed in a fresh QEMU boot.

The independent Python oracle checks exact request, UART and cache bytes;
invalid data, short I/O, EAGAIN/EINTR, loss, allocation failure, cancellation,
deadlines, date rollover, cache reuse and a 64 KiB payload are covered. A second
comparison requires identical full-program logical counters, timestamps,
outcomes and output hashes across languages.

All payload allocations balance with frees, every case ends with zero live
payload bytes, and each full implementation uses at most one payload allocation
at a time. C controls contain no retained Rust code. The common native helper
sections and relocations match across all four images. Both Rust final-ELF ABI
reports and windowed-stack guards pass.

| Observation | C full | Rust full |
| --- | ---: | ---: |
| Explicit transaction-state size | 120 B | 128 B |
| Maximum owned payload | 65,536 B | 65,536 B |
| Maximum payload allocations per transaction | 1 | 1 |
| Observed task-stack watermark | 1,792 B | 2,368 B |
| Reported usable task stack | 16,128 B | 16,128 B |
| Maximum sampled system heap use | 171,688 B | 171,688 B |

State size excludes temporary frames, payload and filesystem/runtime resources.
Stack measurements are cumulative whole-task watermarks including the runner;
they are not isolated pipeline bounds. C's baseline watermark is 1,824 bytes,
slightly above its full-image watermark, which illustrates why subtracting
these maxima is inappropriate. Rust's baseline watermark is 1,936 bytes.

Heap peaks are sampled system observations, not guarantees of equal transient
allocation maxima. Payload counters apply only to the explicit payload owner.
Timing uses a 10 ms target tick and includes QEMU/instrumentation effects; it
does not establish a physical CPU-speed or receiver TTFF advantage.

## Relation to the production size increase

The original production comparison remains **+22,564 bytes**. The separate
Rust code-generation control reduced that increment to **+18,000 bytes**,
saving 4,564 bytes; that optimization has not been adopted into production.
See [PR #523](https://github.com/yongkyuns/nxrs/pull/523) and its linked paired
build and code-generation evidence.

Production's pre-feature baseline already contains Rust startup, allocator,
panic, filesystem open/read/write and I/O error support. Seventeen exact named
counterparts of positive isolated helper entries are present there. Their
isolated deltas sum to 1,671 bytes, but that is not a portable subtraction or
guaranteed saving: inlining and specialization differ in the integrated image.

The evidence supports a meaningful additional cost for this Rust/std
implementation and toolchain. It does not support identifying the whole
production increase as Rust overhead, subtracting 6,608 bytes directly from
production, or treating this gap as an unavoidable minimum for Rust.
