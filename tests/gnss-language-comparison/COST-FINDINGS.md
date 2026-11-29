# Final GNSS cost-control accounting

The retained ELF/map accounting passed for all 16 images and all 30 requested comparisons. Every case reconciles exactly with the `linked_flash` field in `cost-comparison.json`; every analyzed ELF, map, symbol listing, and supplementary disassembly matches its artifact manifest. These are linked allocated bytes, not padded binary sizes.

Source commit: `ffca835a5a4df82768fcf231beb945fc2ba61eb9`.

Source tree: `a0b446379dfb871deb6c9086828931b340b4438f`.

Report SHA256: `115ab7f1202b1ab9ef4659398765719a82950adf25ac2a61db8d6986a8b4e8f4`.

`cost_attribution.py` reproduces complete accounting, calculation identities, exact ELF ranges and all changed names in `cost-attribution.json`, with a readable summary in `cost-attribution.md`. `inspect_cost_details.py` produces `cost-details.json` containing reconciled rodata map entries, named Unicode tables, selected disassembly frames, observed resource maxima, and exact interaction calculations. These generated files are reproduced from the retained CI artifact rather than checked into the repository.

From the repository root, after extracting the final CI artifact, run:

```sh
python3 -B tests/gnss-language-comparison/cost_attribution.py \
  --evidence /absolute/path/to/extracted/target \
  --out /absolute/path/to/analysis/cost-attribution.json
python3 -B tests/gnss-language-comparison/inspect_cost_details.py \
  --accounting /absolute/path/to/analysis/cost-attribution.json \
  --out /absolute/path/to/analysis/cost-details.json
```

Both scripts use Python's standard library, create output parent directories as needed, and refuse to write inside the evidence or benchmark source directory. They do not build or execute firmware. The first script uses the artifact's hash-verified `attribution.py` parser and declared reference mapping. The results identify the calculation source hashes separately from the measured firmware source commit.

## 1. Standard-API source controls yield modest savings

Positive values below mean bytes removed from the original full image under the same policy.

| Source control | Diagnostic-policy saving | Immediate-abort-policy saving |
| --- | ---: | ---: |
| Borrow `Time` in three methods | 48 | Not measured independently |
| Outline download/load/save | 196 | Not measured independently |
| Borrow + outline | 244 | 224 |
| Explicit exact-I/O loops over `std::fs::File` | 552 | Not measured independently |
| Borrow + outline + explicit std File loops | 780 | 708 |
| Native filesystem primitive control | 3,332 | 8,836 |
| Native filesystem + borrow + outline | 3,524 | Not measured |

The ordinary combined standard-API control saves exactly 571 function-body bytes, 200 rodata bytes, 8 literal bytes, and 1 padding byte: **780 bytes total**. Its lean counterpart saves 554 function-body bytes, 144 rodata bytes, and 16 literal bytes, while adding 6 padding bytes: **708 bytes total**.

Under the diagnostic policy, the combined standard-API control removes the `File::read_exact` and `File::write_all` bodies of 137 and 175 bytes, respectively, and adds application exact-loop bodies of 136 and 165 bytes. Its large apparent `aiding_run` shrink (3,081 to 773 bytes) is mainly code moving to three outlined functions: download 1,373 bytes, load-cache 471 bytes, and save-cache 552 bytes. A cache-save closure specialization also falls from 571 to 45 bytes. The entire application-name group has a net reduction of 259 bytes; the standard-filesystem-name group has a reduction of 312 bytes. These sum to the 571-byte body saving.

The baseline application-name group was 7,791 bytes versus C's 4,688, a 3,103-byte gap. The standard-API combined control lowers that named group to 7,532 bytes, leaving a 2,844-byte named-body gap. These groups include inlined library code, safety checks, and compiler choices; they are not pure algorithm costs or intrinsic language overhead.

The explicit-loop control does not demonstrate an EOF heap-allocation saving. The pinned standard implementation uses a static EOF error; this control changes emitted helpers, error propagation, and retained static data while preserving exact-I/O behavior.

Source controls are not perfectly additive. Borrow + outline totals exactly 48 + 196 = 244 bytes saved, but its bodies save 4 more bytes and its padding uses 4 more bytes than the sum of independent controls. Combining the 244-byte structure saving with the 552-byte std-loop saving yields 780 bytes, 16 fewer than the naive 796-byte sum. The native combined control saves 3,524 bytes, 52 fewer than 3,332 + 244.

## 2. Native-filesystem and panic-policy savings interact

The same native-filesystem source change saves 3,332 bytes with diagnostic panic handling and 8,836 bytes with immediate abort. The extra **5,504-byte** saving under immediate abort reconciles as follows:

| Additional saving under immediate abort | Bytes |
| --- | ---: |
| Named flash function bodies | 2,326 |
| Read-only data | 2,992 |
| Literal pools | 176 |
| Text padding | 10 |
| Total | **5,504** |

The full lean native-filesystem saving of 8,836 bytes comprises 4,893 function-body bytes, 3,600 rodata bytes, 304 literal bytes, and 39 padding bytes.

The most prominent lean-only removal is the `StringError` Debug formatter, 1,311 bytes. Its Display formatter contributes a further 261 bytes. Four Unicode lookup bodies total 610 bytes, and `<char>::is_assigned` contributes 105 bytes. These are retained helper bodies rather than operations the aiding pipeline explicitly asks to format.

Nine named Unicode data tables occupy **3,038 bytes**:

| Table family | Bytes |
| --- | ---: |
| `cn_planes_0_3::OFFSETS` + `SHORT_OFFSET_RUNS` | 1,701 |
| `grapheme_extend::OFFSETS` + `SHORT_OFFSET_RUNS` | 911 |
| `default_ignorable_code_point` two tables | 83 |
| `cf` two tables | 87 |
| `white_space::WHITESPACE_MAP` | 256 |
| Total | **3,038** |

All nine are present in diagnostic Rust baseline/full/nativefs and in lean standard full. All nine are absent in lean baseline and lean nativefs. Their input sections are identified by name and exact address/size in the final maps, and those map sums reconcile with each ELF's rodata size. They explain 3,038 of the lean native control's 3,600 rodata bytes removed; the remainder is a net 562 bytes of other rodata and rodata alignment. Diagnostic nativefs retains these shared tables. Consequently the Unicode-table difference across policies is 3,038 bytes, while all other rodata changes net to 46 additional bytes, yielding the observed 2,992-byte interaction.

The pinned std source audit connects `StringError` construction to generic `OpenOptions` invalid-flag-combination errors, whose error-object vtable retains formatting implementations. Ordinary OS errno values use the separate OS error representation; they do not construct `StringError`. The benchmark's options are valid, so the retained invalid-combination error construction is not an observed workload allocation. See [STDLIB-SOURCE-AUDIT.md](STDLIB-SOURCE-AUDIT.md) and [LEAN-SOURCE-AUDIT.md](LEAN-SOURCE-AUDIT.md) for the source-level roots and final ELF vtable evidence; the accounting here establishes the exact bytes present and absent.

The eight native `bench_file_*` helper function bodies total 148 bytes and are included in the result. The control retains Rust ownership, exact loops, checks, and transaction logic. It therefore tests the selected standard filesystem/path/error implementation boundary, not moving the entire algorithm to C. It does not by itself qualify a new production API.

## 3. Panic policy changes the fixed floor and the marginal increment differently

Immediate abort removes **35,640 bytes from the baseline** and **30,320 bytes from the original full image**. The full image becomes smaller, while its increment above its newly smaller baseline rises from 11,476 to 16,796 bytes. The increase in the marginal increment is exactly **5,320 bytes**: 2,297 function-body bytes, 2,848 rodata bytes, 160 literal bytes, and 15 padding bytes. Libraries retained by diagnostic startup can be charged to the workload after that startup dependency disappears.

With native filesystem primitives, the pipeline increment changes only from 8,144 diagnostic bytes to 7,960 lean bytes, a 184-byte decrease. This illustrates why subtracting a universal “std tax” or adding independent savings is inaccurate.

The diagnostic baseline policy reduction reconciles to 21,803 named flash-function bytes, 12,064 rodata bytes, 1,448 literal bytes, 252 text-padding bytes, 57 text bytes outside named ranges, and 16 other allocated bytes. Large removed bodies include `std::sys::backtrace::output_filename` (1,255), `panic_with_hook` (888), `slice_error_fail_rt` (686), and `char::escape_debug_ext` (683), plus many formatting and runtime helpers. This is a changed diagnostic policy, not a behavior-equivalent source optimization.

## 4. The remaining lean fixed gap is measurable, not proven irreducible

The lean Rust baseline still exceeds C baseline by **9,336 bytes**:

| Linked component | Bytes above C baseline |
| --- | ---: |
| Named flash function bodies | 7,713 |
| Literal pools | 408 |
| Text padding | 95 |
| Read-only data | 1,040 |
| Other allocated PROGBITS | 80 |
| Total | **9,336** |

Large retained bodies include `Once::call` (600 bytes), CStr Display (567), runtime cleanup closure (484), native `mm_memalign` (426), native `nxsig_action` (394), native `file_vfcntl` (386), `Utf8Chunks::next` (358), `Thread::new` (333), and thread-ID initialization (252). The application entry grows by 214 bytes. These names show a mix of std startup/cleanup/thread/error support and additional native dependencies.

The 1,040-byte rodata gap includes a 272-byte errno-kind decoding table and an 84-byte native `file_vfcntl` table. Anonymous rodata contributes 388 bytes; the map's merged-string-bearing `.rodata.nx_start.str1.1` section grows by 292 bytes. Those merged strings must not be interpreted as 292 bytes inherently attributable to `nx_start`; the linker places strings from multiple inputs there. Other entries and padding net to 4 bytes.

This is the observed fixed floor for the pinned std/toolchain/startup configuration. The experiment does not establish that all of it is intrinsic to Rust, or that it can be removed while preserving every startup/runtime facility. Lean nativefs full exceeds C full by 12,428 bytes: the 9,336-byte fixed gap plus a 3,092-byte excess pipeline increment (7,960 versus 4,868).

## 5. Copies, frames, and observed stack

Borrowing the three `Time` receivers removes the two observed 24-byte memcpy call sites: one before time injection and one before initial time admission. `State::inject` drops from 1,393 to 1,368 body bytes and from a 128-byte to a 112-byte fixed frame. `aiding_run` drops from 3,081 to 3,063 body bytes; its fixed frame remains 336 bytes. The combined 43-byte body reduction plus 5-byte padding reduction explains all 48 bytes saved.

Outlining lowers `aiding_run`'s fixed frame from 336 to 224 bytes, while introducing download/load/save frames of 160/96/96 bytes. The std combined control uses a 112-byte save-cache frame. These are per-function frame sizes, not sums guaranteed to bound the stack; callers and callees coexist, and other branches determine the observed maximum.

| Image | Observed corpus stack maximum, bytes |
| --- | ---: |
| C full | 1,792 |
| Diagnostic original Rust | 2,368 |
| Diagnostic borrow only | 2,368 |
| Diagnostic structure | 2,288 |
| Diagnostic std combined | 2,304 |
| Diagnostic nativefs | 1,936 |
| Diagnostic native combined | 1,968 |
| Lean original Rust | 2,336 |
| Lean structure | 2,256 |
| Lean std combined | 2,272 |
| Lean nativefs | 1,904 |

These are retained emulator-corpus observations, not hardware timing claims or universal worst-case stack bounds. Every full case has the same observed maximum heap-peak counter of 171,688 bytes, which includes the surrounding runtime; that counter does not separately measure rare retained-but-unexecuted error paths.

No production sources were changed. The results apply to the isolated workload, pinned toolchains, profiles, and retained fixtures. They do not predict the same savings in a production image whose dependency graph already shares different helpers.
