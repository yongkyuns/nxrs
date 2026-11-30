# Production result: retain std, decline the OpenOptions candidate

The optimized production aiding increment is **22,208 linked bytes**, with
**48 bytes of additional static RAM** and **464 bytes of additional firmware
file length**. The earlier retained-panic production pair added 22,564 linked
bytes. The feature increment remains about 22 KB under the release policy.

The proposed OpenOptions specialization does not have the expected large
production opportunity. Both release images already retain string-error
formatting and the same 3,038 bytes of Unicode tables through independent
application callers. There is one shared option-validation callback, with no
evidence of multiple named copies whose removal would supply a separate large
saving. **Decline this candidate for production and stop before building or
adopting it.** Its remaining effect on local instructions, inlining and layout
is unmeasured; this is not a claim of exactly zero possible saving.

This completes the agreed production-first gate. The experiment changes no
production application, GNSS API, HAL, receiver driver, active std patch or
product profile. The source-only candidate remains a clearly marked research
draft in [std-candidate/](std-candidate/README.md).

## Exact production measurement

| Measurement, bytes | Before aiding | With aiding | Increase |
| --- | ---: | ---: | ---: |
| Linked code and initialized data | 805,656 | 827,864 | **22,208** |
| Resident static RAM | 160,220 | 160,268 | **48** |
| Unpadded `nuttx.bin` | 919,808 | 920,272 | **464** |

Before is `ddc455aac1baeb3e993d7c8e16b7034806af356c`; after is
`e2f6adc72df5044b6c2219feeff1be28158ff146`. The latter is exactly one commit
above the former on the PR523/PR505 stack. These are the complete Motion Tracker
CatM product sources, not a small standalone fixture. They are also not an
integration with current main, which has separate owner/service/time changes.

Both use the same checkout and output paths, unchanged
`m5stack-cores3-stamp-catm` profile, effective native configuration, provider
graph, existing std patches, pinned compiler archives and clean build command.
The effective release policy is size optimization with fat Rust LTO, app
optimization `s`, Rust debug metadata level 0, no probe/diagnostic features,
and explicit immediate panic abort. Compiler identity is ESP Rust SDK
`1.100.0.0`, rustc revision `860c29730837cf4d09ed05567438603730388d2a`,
LLVM 23.1.2 and GCC 16.2.0 (`esp-16.2.0_20261109`).

| Internally matched production pair | Aiding linked-flash increment |
| --- | ---: |
| Earlier pair retaining panic reporting | 22,564 B |
| New immediate-abort release pair | 22,208 B |

The new increment is 356 bytes smaller. Each pair is internally matched; the
two runs used different output paths, including the private std source path.
Their absolute image-size difference is therefore not a strictly isolated
panic-only measurement. The conclusion needed here is narrower: release
settings do not make the measured aiding increment disappear.

## Where the 22,208 bytes reside

Final ELF ranges and link-map inputs reconcile exactly:

| Linked component | Net increase |
| --- | ---: |
| Named flash function bodies | 21,152 B |
| Flash literal pools | 500 B |
| Text alignment padding | 44 B |
| Read-only data | 464 B |
| Initialized RAM data stored in the image | 48 B |
| **Total** | **22,208 B** |

There is no change in text outside named function ranges. At section level,
`.flash.text` grows 21,696 bytes, `.flash.rodata` grows 464 bytes, and
`.dram0.data` grows 48 bytes.

The largest named-body changes are:

| Final body containing the code | Net increase |
| --- | ---: |
| Communications owner, including inlined download/cache orchestration | 11,030 B |
| GNSS acquisition worker body in its thread-entry shim | 1,886 B |
| UBX artifact validation/start (`Aiding::begin_artifact`) | 1,331 B |
| Main/startup and argument handling | 1,135 B |
| Other named function changes, net | 5,770 B |
| **Named flash bodies** | **21,152 B** |

These names describe where emitted bytes reside. They include inlined library
code, checks, ownership/error handling and compiler decisions. They do not
divide the total into pure algorithm and Rust-language overhead. The GNSS row
is code in the existing worker; it is not evidence of an added thread.
The complete ranges and changed identities are in
[release-accounting.json](release-accounting.json).

The binary file grows much less than the linked payload because the text
segment still begins at physical image offset `0x20000` and rodata still begins
at `0xd0000` in both images. Text and initialized-data growth consume existing
alignment space; rodata grows by 464 bytes at the end. The small file-length
change does not mean the additional code occupies no flash space.

## Why the std candidate fails the production gate

The isolated lean experiment found a real dependency: generic file-option
validation retained custom string-error construction, whose vtable retained
Debug formatting and Unicode data. Its native-file control saved 8,836 linked
bytes, but also narrowed path/I/O adaptation. It was never a measured saving
for this std-preserving candidate or for the product.

The new release product contains these exact shared components:

| Selected component | Before aiding | With aiding |
| --- | ---: | ---: |
| StringError Debug formatter | 1,133 B | 1,133 B |
| All six selected StringError trait methods | 1,198 B | 1,198 B |
| Four selected Unicode lookup functions | 594 B | 594 B |
| Nine selected Unicode tables | 3,038 B | 3,038 B |
| One `OpenOptions::_open` body | 127 B | 127 B |
| One Unix open callback containing validation | 467 B | 467 B |

The Debug row is contained in the six-method row; these rows are not additive
removable budgets. Standalone string/character Debug helpers from the earlier
policy are no longer separately named. Their absence as separate symbols does
not establish removal of the behavior. The nine tables are byte-identical in both release
images and in the earlier product pair. Their concatenated final payload hash
in exact-name order is:

`d4866f6fc742f0abf6850f51cfa54fa4ab566fafe985110a212a65fb6afb34c7`

Final machine instructions prove independent string-error construction:

| Caller | Before proven string-error call sites | After proven sites |
| --- | ---: | ---: |
| Main/argument validation | 12 | 13 |
| Endpoint parsing | 2 | 2 |
| Modem shutdown | 1 | 1 |
| Communications shutdown | 1 | 1 |
| **Outside filesystem opening** | **16** | **17** |

The shared open callback separately contains three string-error constructor
calls in each image. The audit ties retained relocations to final adjacent
`L32R`/`CALLX8` instructions, matching registers, mapped literal locations and
literal values equal to the constructors' exact final ELF addresses. This is
stronger than identifying symbols by name. Counts are static call sites, not
observed execution frequency or heap allocations on successful transactions.
See [release-retention.json](release-retention.json) for every verified site.

Removing the filesystem callback's error references would leave the other
callers and their shared formatting dependencies. The two selected
option-opening bodies total 594 bytes in each image; their matching literal inputs
are 48 and 44 bytes respectively. The source and final ranges do not show a
large replicated validation implementation. A draft could still change local
code or caller specialization, but the proposed large dependency-removal
benefit is unavailable while these independent roots remain. That does not
justify taking on a std patch and its behavioral qualification for this product.

## What this means for NXRS

Keep ordinary std as the application API and retain the existing generic aiding
interfaces. This result supplies no reason to introduce a parallel filesystem
layer or maintain this std draft as a production patch.

It also does not resolve the standalone Rust/C findings. That frozen lean
workload still has a **9,336-byte baseline difference** and an **11,928-byte
excess feature increment** with its original std APIs. Shared costs in a larger
application do not make them free in a smaller application. The experiments
do not establish negligible std overhead across NXRS, nor an irreducible
Rust-language tax, nor physical CPU/latency equivalence.

For the current aiding implementation, the already measured application
structure controls are a better-supported next optimization lead: the
combined outlining/borrowing control saved 4,564 linked bytes in the earlier
production policy. That change was not applied here, its saving is not
transferred to this release pair, and its runtime stack/timing qualification
remains open. The present work stops at the agreed std production gate.

## Qualification and evidence

- Two fresh complete release builds and final Xtensa executable checks passed.
- All 17 matched input receipts are byte-equal; both sources are clean and
  exactly identify the pinned commits and trees.
- Each image passed the target ABI gate with 135 witnesses: 134 compatible
  entries and one explicitly known-unsupported `SIG_IGN` entry, with no errors.
  This is not a claim that the general signal API is fully qualified.
- Both existing windowed-stack guards passed. They are static code guards,
  not runtime high-water or worst-case stack bounds.
- Candidate architecture checks passed for 89 packages; all 32 host HAL
  boundary tests passed, inspecting 23 capabilities.
- The artifact archive SHA-256 and all retained artifact/helper hashes verify.
  Replaying the comparison locally produced a byte-identical report.
- The map ledger and retention audit ran against the verified final ELFs.
  No firmware was executed locally or newly runtime-qualified by this run.
  Hardware timing, receiver TTFF, physical I/O and heap/stack runtime claims
  remain separate from this footprint result.

Measurement identity:

| Evidence | Identity |
| --- | --- |
| Experiment commit | `037da977ed38655203d39caf9aad7921aa886334` |
| Experiment tree | `ebcd066b6067599902dc402c101d690cecadafbc` |
| Successful workflow | [46332751316](https://github.com/yongkyuns/nxrs/actions/runs/46332751316) |
| Job | `141566104190` |
| Complete artifact | [15340087808](https://github.com/yongkyuns/nxrs/actions/runs/46332751316/artifacts/15340087808), 103 files, 16,461,721 bytes |
| Artifact SHA-256 | `d33422dd2c15a8cae2a1b4f1a33843ebee7986ecc81a29ea4a7018a421a8e9f1` |
| Replayed comparison SHA-256 | `c274c45b276448103c4d8153ebafdf24bd57b858d239c1d08b33bfe3cba2396f` |

The report and calculation-only follow-up commits identify these immutable
measured inputs; they do not claim that a std candidate was compiled or tested.
See [README.md](README.md) for build and replay commands and
[PRODUCTION-PREFLIGHT.md](PRODUCTION-PREFLIGHT.md) for the earlier-policy audit.
