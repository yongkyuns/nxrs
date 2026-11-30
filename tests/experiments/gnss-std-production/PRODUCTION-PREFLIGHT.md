# Production std retention preflight

This is the earlier-policy preflight. The completed
[immediate-abort production follow-up](RESULTS.md) confirms the independent
roots and records the decision to decline the candidate for production.

## Decision supported by the existing evidence

An OpenOptions-only change does **not remove a unique string-error/Unicode root
from the retained production pair**. Both images already retain these helpers,
and final machine instructions prove independent calls to the same string-error
constructors from command validation and shutdown. The isolated lean filesystem
control's 8,836-byte reduction therefore is not a forecast for this product.

A small std change could still alter local flag-classification, callback,
literal, or alignment costs. This audit makes no exact-zero claim and provides
no measured patch saving. Repeat the retention check on the new production
immediate-abort pair before deciding whether a patch experiment is justified.
If that pair confirms the same independent roots, the specific proposal to
remove StringError/Unicode by specializing OpenOptions has no unique root to
eliminate; an isolated-scale saving has no support from this mechanism.

## Evidence scope and method

The audited files are the existing `gnss-overhead-evidence/paired` artifacts:

| Case | Source | Initialized linked payload |
| --- | --- | ---: |
| Before aiding | `ddc455aac1baeb3e993d7c8e16b7034806af356c` | 854,272 B |
| With aiding | merge `eb54a755aa0657d0c78a2aff35528b668f983807`, parents `ddc455a` and PR523 head `e2f6adc` | 876,836 B |

Both are the CatM production application with size optimization, trace-only
backtrace, and **`panic_immediate_abort=0`**. These are diagnostic-policy images,
not the new lean images and not current-main integration. Their compiler is ESP
Rust `1.100.0.0`, rustc `860c29730837cf4d09ed05567438603730388d2a`, LLVM 23.1.2,
and GCC 16.2.0. The candidate tree is
`e166b482d2744ab0b666411d3c8e5bea204263f4`, also the PR head's recorded tree.

`production_preflight.py` reuses the existing `attribution.py` ELF range parser:
exact `(address, size, section)` aliases are deduplicated and other overlaps are
rejected. Selection uses explicit demangled identities, not broad substring
buckets. Both `.flash.text` and `.flash.rodata` map sums reconcile to the final
ELF. The helper records exact named input sections and literal contributions,
all selected function ranges, table bytes/hashes, and final call-site evidence
in `production-preflight.json`. Full-pair accounting belongs to `account.py`.

## Exact retained overlap

Every row below has the same amount before and after aiding. The named function
ranges exactly equal the corresponding map `.text` input bytes in these cases.
The literal column uses the matching raw-symbol input sections. These rows locate
retained code and data; they are **not additive removable budgets**.

| Exact selected functions or tables | Before body/data bytes | After body/data bytes | Literal bytes in each |
| --- | ---: | ---: | ---: |
| Six StringError trait methods | 86 | 86 | 16 |
| Three custom-owner helpers plus `Error::new<&str>`, `Error::new<String>`, `Error::new<cellular::Error>` | 261 | 261 | 32 |
| Four Unicode lookup functions | 594 | 594 | 32 |
| `char::escape_debug_ext` | 732 | 732 | 100 |
| `str::Debug::fmt` | 346 | 346 | 24 |
| `OpenOptions::_open` plus Unix `File::open` closure | 597 | 597 | 32 |
| Nine named Unicode read-only tables | 3,038 | 3,038 | — |

In particular, StringError Debug is a 21-byte forwarding body in each production
image; it is not the isolated lean image's 1,311-byte inlined formatter.
`OpenOptions::_open` is 127 bytes and the generic Unix open closure is 470 bytes
in each production image. Code placement and sharing change with the whole
image; matching a name across experiments does not make its size a saving.

The nine Unicode tables have identical contents across these production images.
Concatenating their final ELF payloads in exact-name order yields SHA-256:

`d4866f6fc742f0abf6850f51cfa54fa4ab566fafe985110a212a65fb6afb34c7`

Each table has its own final range, containing map input, and hash in the JSON.
For comparison, the isolated lean baseline and nativefs image have none of the
selected Unicode or StringError symbols; the isolated lean full image has these
3,038 table bytes. That dependency-sharing difference is precisely why its
nativefs result cannot be transferred to production.

## Independent constructor roots in final instructions

The replay helper starts from retained `R_XTENSA_SLOT0_OP` relocation sites,
recognizes only adjacent final `L32R` and matching-register `CALLX8` instructions,
decodes the final literal address, reads the literal word from the final ELF,
and requires that word to equal the selected constructor's final ELF address.
The instruction and literal must each have a containing final map input. A raw
symbol prefix is accepted only when it uniquely identifies one exact alias
range; the final address check remains mandatory. Nonadjacent references are
not called proven calls. These counts describe static call sites, not execution
frequency.

| Exact caller | Constructor | Before proven sites | After proven sites |
| --- | --- | ---: | ---: |
| `motion_tracker::main` | `Error::new<&str>` | 11 | 12 |
| `motion_tracker::main` | `Error::new<String>` | 1 | 1 |
| `communications::uplink::Endpoint::parse` | `Error::new<&str>` | 2 | 2 |
| `communications::uplink::Modem::stop` | `Error::new<&str>` | 1 | 1 |
| `communications::Communications::stop` | `Error::new<&str>` | 1 | 1 |
| `communications::uplink::Modem::stop` | `Error::new<cellular::Error>` | 1 | 1 |
| Unix `File::open` closure | `Error::new<&str>` | 3 | 3 |

Thus there are at least **16/17 proven string-error sites outside filesystem
opening**, plus independent typed-error ownership. This is stronger than merely
seeing the constructor names in `nm` output.

For one concrete before-aiding example, final bytes `81 82 30 e0 08 00` at
`0x42044e89` load the word at `0x42011094` and call through register 8. That
little-endian word is `38 34 08 42`, exactly `0x42083438`, the final
`Error::new<&str>` address. The after-aiding counterpart at `0x42044d86` has
bytes `81 c5 30 e0 08 00`; its literal at `0x4201109c` contains `0x42088430`,
the corresponding final constructor. The JSON contains all verified sites.

These are ordinary API error paths. The original baseline's
[runtime Options parser](https://github.com/yongkyuns/nxrs/blob/ddc455aac1baeb3e993d7c8e16b7034806af356c/app/motion-tracker/src/runtime.rs)
constructs string errors for invalid options and an owned-string error for an
unknown argument. Its
[endpoint parser and modem shutdown](https://github.com/yongkyuns/nxrs/blob/ddc455aac1baeb3e993d7c8e16b7034806af356c/app/motion-tracker/src/communications/uplink.rs)
also construct string errors. Removing panic diagnostics does not remove the
required behavior of these recoverable error paths.

Pinned current main `5ff864d0b1e86fe5726609173a5fb5ba3772642c` still has independent
roots in
[runtime argument validation](https://github.com/yongkyuns/nxrs/blob/5ff864d0b1e86fe5726609173a5fb5ba3772642c/app/motion-tracker/src/runtime.rs),
[communications validation, TLS errors and shutdown](https://github.com/yongkyuns/nxrs/blob/5ff864d0b1e86fe5726609173a5fb5ba3772642c/app/motion-tracker/src/communications.rs),
and [modem shutdown](https://github.com/yongkyuns/nxrs/blob/5ff864d0b1e86fe5726609173a5fb5ba3772642c/app/motion-tracker/src/communications/uplink.rs).
This is source evidence of continued independent uses, not a measurement of the
current-main ELF or a substitute for the forthcoming lean pair.

## Scope and qualification if a small std change is still pursued

The pinned
[Unix filesystem implementation](https://github.com/esp-rs/rust/blob/860c29730837cf4d09ed05567438603730388d2a/library/std/src/sys/fs/unix.rs)
converts/validates the path before the callback classifies options. Invalid modes
construct custom `Error::new` payloads; successful valid opens do not execute
those allocations. An OpenOptions-only specialization therefore does not
establish a reduction in successful-I/O heap traffic or steady-state UART work.

The directly affected production paths and their necessary checks are:

| Path | Required qualification |
| --- | --- |
| Device setup and reopen | Preserve read/write/append classification, `O_CLOEXEC`, masking of access bits in custom flags, mode, and `open` EINTR retries. Existing device callers include read/write I2C and nonblocking cellular UART opens, and read-only TLS entropy opens. |
| General path and invalid-option failures | Preserve NUL/path-error precedence, short/long-path adaptation, validation order, exact kind/message, and custom payload observability through `get_ref`, `into_inner`, and downcasting. A static-error substitution changes this contract. |
| Aiding cache load/save | Keep the existing read-only load and write/create-new save behavior, short-I/O handling, EOF/zero-write errors, sync-before-publish, close-before-rename, cleanup after failure, and preservation of the previous published record. |
| Streaming and backpressure | Ordinary `Read`/`Write`, raw errno, Interrupted/WouldBlock interpretation, partial transfers and poll deadlines remain separate paths. A change to open classification supplies no evidence of lower per-poll latency. |
| Ownership and teardown | Preserve one descriptor owner, one close attempt on drop, no close retry on EINTR, joined worker retirement, and existing sticky failures. File cleanup must still work after open/read/write/sync/rename failures. |

The actual aiding cache uses the options shown in
[PR523's ArtifactCache](https://github.com/yongkyuns/nxrs/blob/e2f6adc72df5044b6c2219feeff1be28158ff146/service/navigation/src/aiding/artifact.rs):
`File::open` for load and `write(true).create_new(true)` for save. Its
[communications owner](https://github.com/yongkyuns/nxrs/blob/e2f6adc72df5044b6c2219feeff1be28158ff146/app/motion-tracker/src/communications/aiding.rs)
treats cache persistence as optional; failure must not discard a usable download.
Physical storage latency and scheduling remain unmeasured by this static audit.

The replay is deliberately read-only. It performs no local Rust build, emulator
execution, firmware run, or source mutation. The new lean production pair must
supply its own provenance, final ranges, map and call proof. Only then can the
production gate be closed; no patch saving is measured here.

## Replay

`production_preflight.py` accepts independently located baseline and candidate
evidence directories. Each must contain a final `nuttx/nuttx` or `firmware.elf`,
the matching map, demangled symbols, and retained `rust-relocations.txt` (at the
root or under `frontend`). Pass the existing attribution parser explicitly:

```sh
python production_preflight.py \
  --baseline /path/to/evidence/baseline \
  --candidate /path/to/evidence/candidate \
  --attribution /path/to/tests/gnss-language-comparison/attribution.py \
  --out /path/to/production-retention.json
```

The helper does not depend on objdump output or `-r`. Its own SHA-256, the reused
parser SHA-256, input ELF/map/symbol/relocation hashes, and available provenance
and source receipts are retained in the output.
