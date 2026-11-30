# Immediate-abort production retention

## Production gate

**The independent StringError/Unicode roots survive in both immediate-abort
production images.** An OpenOptions-only change cannot eliminate these roots
while the existing production error paths remain. The new aiding code also uses
the existing shared OpenOptions implementation; it does not add another copy of
that validation body. The proposed large dependency-removal mechanism is
therefore unavailable in this product pair.

Recommendation: close this candidate at the production gate. A rewrite might
still change a few local instructions, callback costs, literals or alignment;
this audit does not prove an exact-zero effect. No patch has been built or
measured, and these findings are not a complete or irreducible language cost.

## Evidence and replay

The evidence is [run 46332751316](https://github.com/yongkyuns/nxrs/actions/runs/46332751316),
job `141566104190`, artifact `15340087808`, from experiment commit
`037da977ed38655203d39caf9aad7921aa886334`. The supplied, verified artifact digest
is `d33422dd2c15a8cae2a1b4f1a33843ebee7986ecc81a29ea4a7018a421a8e9f1`.

The retained receipts identify clean baseline
`ddc455aac1baeb3e993d7c8e16b7034806af356c` and clean candidate
`e2f6adc72df5044b6c2219feeff1be28158ff146`, using the same CatM product profile,
size optimization, trace-only selection and **`panic_immediate_abort=1`**.
The compiler remains rustc `860c29730837cf4d09ed05567438603730388d2a`, ESP Rust
1.100.0.0, LLVM 23.1.2 and GCC 16.2.0. This is the immutable PR523 source pair,
not a current-main integration build.

The unchanged `production_preflight.py` completed successfully against both new
evidence directories. `release-retention.json` records exact selected identities,
alias-deduplicated function ranges, reconciled maps, final pointer/call evidence,
table contents/hashes, and input/source receipts. Full image accounting is
reported separately by the parent investigation.

## Shared dependencies remain

| Selected component | Baseline | Candidate | Interpretation |
| --- | ---: | ---: | --- |
| Six StringError methods | 1,198 B | 1,198 B | Includes one 1,133-byte Debug formatter in each |
| Custom ownership helpers and three error constructors | 257 B | 257 B | Retained independently of OpenOptions |
| Four Unicode lookup bodies | 594 B | 594 B | Same named body sizes |
| Nine named Unicode tables | 3,038 B | 3,038 B | Byte-identical contents |
| Standalone `str::Debug` / `char::escape_debug_ext` / `char::is_assigned` | 0 B | 0 B | Their absence as separate symbols does not mean formatting was removed; the StringError Debug body changed shape |

The StringError method input sections have 120 literal bytes in each image;
custom ownership/constructors have 40 and Unicode lookups have 32. All selected
function sizes reconcile to their exact raw-symbol map inputs. These are
retention locations, not separately removable amounts.

The combined Unicode payload SHA-256, concatenated in exact-name order, is the
same in both new images and the old diagnostic pair:

`d4866f6fc742f0abf6850f51cfa54fa4ab566fafe985110a212a65fb6afb34c7`

## Independent roots are proven in the final immediate-abort code

The unchanged conservative recognizer proves **20/21 constructor call sites**,
including **16/17 string-error sites in exact known nonfilesystem callers**:

| Caller | Constructor | Baseline sites | Candidate sites |
| --- | --- | ---: | ---: |
| `motion_tracker::main` | `Error::new<&str>` | 11 | 12 |
| `motion_tracker::main` | `Error::new<String>` | 1 | 1 |
| `Endpoint::parse` | `Error::new<&str>` | 2 | 2 |
| `Modem::stop` | `Error::new<&str>` | 1 | 1 |
| `Communications::stop` | `Error::new<&str>` | 1 | 1 |
| `Modem::stop` | `Error::new<cellular::Error>` | 1 | 1 |
| Unix open closure | `Error::new<&str>` | 3 | 3 |

Each counted site has a retained relocation anchor, final adjacent matching
`L32R`/`CALLX8` instructions, a final literal word equal to the target
constructor's final ELF address, and containing map inputs. These are static
sites, not runtime frequencies. Nonadjacent references are deliberately omitted
from this count.

For example, the candidate's `motion_tracker::main` has bytes
`81 2f 31 e0 08 00` at `0x42044bd6`. Its literal at `0x42011094` contains
`a4 24 08 42`, exactly the candidate `Error::new<&str>` address `0x420824a4`.
The candidate also calls `Error::new<String>` through the verified literal
`0x42011104 -> 0x42056124`. Thus the conclusion does not depend on a hypothetical
panic root or on merely seeing a name in the symbol table.

## Remaining OpenOptions implementation

| Exact final function | Baseline range | Candidate range | Body bytes in each |
| --- | --- | --- | ---: |
| `OpenOptions::_open` | `0x4207d380` | `0x420825fc` | 127 |
| Unix `File::open::{closure#0}` | `0x4207d400` | `0x4208267c` | 467 |

There is one deduplicated range for each function in each image: **594 body
bytes total**, unchanged by aiding. Their matching literal input sections total
48 bytes before and 44 bytes after; this is a literal-sharing change, not added
validation code. Comparing the final function bytes after masking only L32R
address immediates gives identical bodies between the pair.

The `.xt.prop`-safe retained disassembly confirms the structure:

- `_open` performs the short-path copy/NUL check or selects the allocating
  long-path fallback. It then uses the single Unix open callback.
- The callback contains access-mode classification, creation-mode validation,
  flag/mode construction, the native open call, errno conversion and EINTR
  retry handling. Its entire 467 bytes are not redundant validation.
- The short-path adapter and allocating fallback both reference the same
  callback. In the candidate these references occur at `0x42082647` and
  `0x4208287f`, targeting `0x4208267c`.
- Final literal loads referencing `_open` increase from 10 to 12. The two new
  references are in the existing communications `serve` body at `0x42060c1f`
  and `0x4206646e`, both targeting `0x420825fc`. They reach calls at
  `0x42060c22` and `0x42066475`; the intervening argument moves in the second
  sequence do not overwrite the target register. Aiding's load/save therefore
  share the existing implementation.

There is some local repeated logic inside the single callback: access and
creation validation reload option bits, and two error branches construct the
same creation-without-write message. Four constructor-address loads feed three
final string-error call instructions because two branches share a call site.
This is general validation within one shared implementation, not independently
replicated validation for every product caller. It does not supply a new
production-scale justification for the proposed dependency-removal patch.

A private classifier might still improve local specialization, but proving that
would require its own paired build and preservation of path-error precedence,
messages/custom error payloads, flags/mode, retries and ownership. No successful
open executes the invalid-option string allocations, and no per-I/O latency or
heap improvement follows from retaining fewer invalid-option instructions.
The available measurements support ending this experiment here.
