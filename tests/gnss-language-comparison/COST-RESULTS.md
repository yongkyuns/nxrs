# GNSS Rust/std costs: what is avoidable

The measured ordinary-std image still has a material cost relative to C.
The existing immediate-abort policy avoids most of the original diagnostic
baseline difference, but it does not make this workload's std overhead negligible.
Small source changes recover hundreds of bytes. A narrower filesystem boundary
recovers several kilobytes while keeping the aiding implementation in Rust;
that saving has not yet been achieved through the ordinary public std filesystem
API alone.

These conclusions come from 16 complete target images, rather than estimates
from source or object-file sizes. No production firmware, HAL or std patch was
changed by this experiment.

## Completed production follow-up

The subsequent [matched production release pair](../experiments/gnss-std-production/RESULTS.md)
measures the complete PR523/PR505 stacked product under immediate abort:
805,656 to 827,864 linked bytes, a **22,208-byte aiding increment**, plus 48
static-RAM bytes and 464 firmware-file bytes. The earlier production pair's
increment was 22,564 bytes. Each pair is internally matched; their differing
output paths prevent treating their absolute cross-run difference as an
isolated panic-only saving.

Both new product images already retain the same 3,038-byte Unicode tables and
independent string-error constructor calls from argument validation, endpoint
parsing and shutdown. The proposed OpenOptions specialization therefore cannot
remove those shared dependencies from this product. The production gate
declined the candidate before a patch build or adoption; its remaining local
size effect is unmeasured. The 8,836-byte native-file fixture saving is not a
production forecast.

This result does not remove the isolated 9,336-byte baseline difference or the
11,928-byte excess feature increment documented below. It does not establish
negligible std overhead across NXRS. The original measurements and their
qualification scope remain unchanged.

## Measurement identity and qualification

- Measured source: [`ffca835a5a4df82768fcf231beb945fc2ba61eb9`](https://github.com/yongkyuns/nxrs/commit/ffca835a5a4df82768fcf231beb945fc2ba61eb9).
- Measured tree: `a0b446379dfb871deb6c9086828931b340b4438f`.
- Successful [workflow run 46322049049](https://github.com/yongkyuns/nxrs/actions/runs/46322049049), job `141532162597`.
- [Complete evidence artifact 15334594536](https://github.com/yongkyuns/nxrs/actions/runs/46322049049/artifacts/15334594536), 104,964,866 bytes.
- Artifact SHA-256: `677196e754891efcf09f6bc0776e1707a4000fab9961469d9133cbc24268d0dd`.
- Replayed report SHA-256: `115ab7f1202b1ab9ef4659398765719a82950adf25ac2a61db8d6986a8b4e8f4`.

The eleven distinct host programs passed the independent oracle and strict
formatting gate. All sixteen target images built and executed successfully;
full programs passed the 61-case aiding oracle, and baselines passed their
corresponding baseline expectations. All full programs agree on outcomes,
logical counters, timestamps, request/UART/cache bytes and ownership observations.
Native configurations and emitted common C helper code match. Rust ABI and
windowed-stack checks pass. Every declared source/profile overlay is verified.

After downloading and verifying the artifact, the retained report was replayed
locally without executing firmware. Its bytes reproduced exactly. The four
original controls also reproduced the prior linked-flash, static-RAM and binary
size measurements exactly. Separate ELF/map calculations reconcile all sixteen
images and thirty comparisons.

The target is ESP32-S3/NuttX, using the same pinned SDK as the preceding study:
Rust 1.100.0-nightly (`860c29730837cf4d09ed05567438603730388d2a`), ESP Rust SDK
1.100.0.0, LLVM 23.1.2 and GCC 16.2.0 (`esp-16.2.0_20261109`). Rust uses the
frontend's size profile and fat LTO. Native C uses `-Os` with the common
non-LTO boundary preserved. This remains Rust/LLVM versus C/GCC, not a
same-backend isolation of language semantics. No clang/llc executable was found
in the selected SDK roots; the host `/usr/bin/clang` is not a qualified target
alternative.

The lean controls apply the existing immediate-abort policy to the frozen
experiment. That is also the normal default policy when tracing is not explicitly
requested, but these are not measurements of the complete current production
application. The ordinary corpus does not exercise arbitrary Rust panics.

## Correcting the baseline interpretation

The preceding benchmark explicitly selected `trace-only-backtrace=true` and
`panic-immediate-abort=false`. Its **44,976-byte** Rust baseline difference
included panic reporting, backtraces and their retained dependencies. It must
not be called an unavoidable std startup tax.

Changing only `panic-immediate-abort` to true gives:

| Baseline | Linked flash, bytes | Above C baseline |
| --- | ---: | ---: |
| C | 211,426 | 0 |
| Rust with diagnostic panic handling | 256,402 | 44,976 |
| Rust with immediate abort | 220,762 | 9,336 |

The policy removes **35,640 bytes**, or 79.2% of the original baseline gap.
It changes panic diagnostics and termination routing: message, hook and
backtrace work are bypassed. This is a policy tradeoff, not a behavior-equivalent
optimization of the diagnostic build. The same option removes **30,320 bytes**
from the original full Rust image, which falls from 267,878 to 237,558 bytes.

The default-policy selection is confirmed both in the frozen frontend and in
the [current frontend inspected at 29b7abad](https://github.com/yongkyuns/nxrs/blob/29b7abadd79ba0195c123c513cf6151856bb96ec/tools/build/src/nuttx.rs).
The [current CoreS3 profile](https://github.com/yongkyuns/nxrs/blob/29b7abadd79ba0195c123c513cf6151856bb96ec/platform/cores3/profile.toml)
does not explicitly request diagnostics. See [the pinned source audit](STDLIB-SOURCE-AUDIT.md)
for the exact policy and API details.

## The lean workload still has a substantial gap

All values in this table are complete final linked code/data bytes. Feature
increments subtract the matching language and panic-policy baseline.

| Implementation | Full linked flash | Feature increment | Increment above C | Full image above C |
| --- | ---: | ---: | ---: | ---: |
| C | 216,294 | 4,868 | 0 | 0 |
| Rust, diagnostics, original std APIs | 267,878 | 11,476 | 6,608 | 51,584 |
| Rust, immediate abort, original std APIs | 237,558 | 16,796 | 11,928 | 21,264 |
| Rust, immediate abort, combined std-preserving source changes | 236,850 | 16,088 | 11,220 | 20,556 |
| Rust, immediate abort, native-file control | 228,722 | 7,960 | 3,092 | 12,428 |

The original lean std pipeline adds 3.45 times the C pipeline's linked bytes.
Its total full-image gap decomposes exactly as:

```text
21,264 = 9,336 fixed baseline difference + 11,928 excess feature increment
```

The native-file control reduces the excess feature increment by **8,836 bytes**,
or 74.08%, while still leaving a 3,092-byte incremental difference. It leaves the
same 9,336-byte Rust baseline and thus a 12,428-byte full-image gap. That residual
includes implementation, remaining std use, safety machinery and compiler
differences. It is not a measured irreducible Rust-language cost.

## What the std-preserving source changes accomplish

The source controls keep bounds checks, validation, checked arithmetic,
ownership, cleanup, short-I/O handling, retry behavior and transaction semantics.

| Change | Saving with diagnostics | Saving with immediate abort |
| --- | ---: | ---: |
| Borrow the 24-byte time sample in three methods | 48 | Not separately measured |
| Outline download, cache load and cache save | 196 | Not separately measured |
| Both structural changes | 244 | 224 |
| Explicit exact-I/O loops over the same std File | 552 | Not separately measured |
| Structural changes plus std File loops | 780 | 708 |

These are useful, limited improvements. The tested std-preserving combination
does not close most of the gap. A large shrink in the entry function alone is
misleading: much of its code moves into outlined callees. The reported savings
include all those callees and all changed constants and padding.

The explicit-loop control does not remove EOF heap allocation: the pinned std
already uses static, nonallocating EOF/zero-write errors. It changes generated
helpers, error propagation and retained data. Combined savings also differ
slightly from the sum of isolated savings. Full-image measurements are required.

## Why the native-file control saves 8,836 bytes

The full transaction remains Rust. A private Rust owner closes each file once;
Rust implements cache policy, exact-I/O loops, payload ownership, validation,
time selection and injection. The eight C helpers only translate native file
headers, scalar syscalls and errno classes; their 148 bytes of function bodies,
and their other linked contributions, are included in the full image.

The control preserves create-new mode, permissions, `O_CLOEXEC`, open/fsync
EINTR retries, and the pinned close/rename/unlink behavior. It reuses C-string
paths already supplied by the fixture ABI. Ordinary `std::io` remains on the
source/UART boundary, and the payload remains a checked `Vec` owner.

It therefore measures a narrower filesystem/path/error boundary. It does not
show that an entire algorithm must be written in C, nor that a parallel native
filesystem API should become the NXRS application model. It does not isolate
each filesystem subcomponent independently.

The exact lean saving is:

| Removed linked component | Bytes |
| --- | ---: |
| Function bodies | 4,893 |
| Read-only data | 3,600 |
| Literal pools | 304 |
| Text padding | 39 |
| **Total** | **8,836** |

Final source, vtable and disassembly evidence identifies a concrete dependency:
generic `OpenOptions` validation retains custom string-backed error construction.
The error-object vtable retains Debug and Display formatters even though this
workload never formats that error. The Debug path retains Unicode lookup code
and data. The lean full image contains a 1,311-byte StringError Debug formatter,
a 261-byte Display formatter and **3,038 bytes of named Unicode tables** that
are absent in lean baseline and lean native-file control.

All admitted file options are valid. The invalid-option custom-error allocation
and formatting paths are retained flash, not work observed on these transactions.
Ordinary errno conversion and the static EOF errors are different paths.
See [LEAN-SOURCE-AUDIT.md](LEAN-SOURCE-AUDIT.md) for actual pointer/call chains
and [COST-FINDINGS.md](COST-FINDINGS.md) for complete byte accounting.

This also explains the policy interaction. The same native-file source change
saves only **3,332 bytes** under diagnostic panic handling, because that baseline
already retains much of the formatting/Unicode machinery. Under immediate abort,
the saving is **5,504 bytes larger**. The full image becomes smaller when
diagnostics are removed, yet the apparent std feature increment rises from
11,476 to 16,796 bytes because formerly shared dependencies become attributable
to the workload. There is no universal additive std-tax constant.

## What remains in the 9,336-byte lean baseline

The exact accounting is 7,713 bytes of named function bodies, 408 literal bytes,
95 text-padding bytes, 1,040 rodata bytes and 80 other initialized bytes.

Actual retained call chains include standard-fd/argument/signal setup,
stdout cleanup, Once synchronization, thread/TLS support, allocation support
and associated native functions. The cleanup write-error path registers an
OS-functions table containing a formatter pointer. That pointer retains OS-error
and C-string/UTF-8 display machinery even when the fixture never prints a Rust
error. A contended Once path retains thread/parking support even though the
fixture spawns no Rust workers.

Those are concrete implementation dependencies to investigate. Their presence
does not show that they execute on every transaction, and it does not justify
deleting startup, cleanup or synchronization behavior. This experiment has not
demonstrated removal of the remaining floor under the full ordinary-std
startup contract.

## RAM, stack and execution limits

| Full image | Static RAM | Transaction state | Observed task stack maximum |
| --- | ---: | ---: | ---: |
| C | 54,700 | 120 | 1,792 |
| Original diagnostic Rust | 54,900 | 128 | 2,368 |
| Original lean Rust | 54,836 | 128 | 2,336 |
| Lean combined std-preserving changes | 54,836 | 128 | 2,272 |
| Lean native-file control | 54,836 | 128 | 1,904 |

All full variants have the same 65,536-byte maximum explicit payload,
at most one payload acquisition per case, balanced release observations and
the same sampled whole-system heap peak of 171,688 bytes. The feature adds no
static RAM within either language baseline. Lean Rust's fixed static-RAM gap
is 136 bytes; its transaction-state difference is 8 bytes.

These are workload observations. Sampling does not bound all transient native
or std allocations, and retained invalid-option paths are not exercised heap
activity. Stack watermarks include the common runner and are not universal
worst-case bounds. Subtracting separate cumulative baseline watermarks is not
a valid measure of a feature's stack requirement. QEMU timing does not establish
physical CPU or latency parity.

## Binary storage has an additional alignment effect

Linked code/data and actual firmware file length must both be reported:

| Image | Linked flash | `firmware.bin` bytes |
| --- | ---: | ---: |
| C baseline | 211,426 | 247,132 |
| C full | 216,294 | 247,124 |
| Lean Rust baseline | 220,762 | 248,172 |
| Lean Rust full | 237,558 | 317,372 |
| Lean std-preserving combined full | 236,850 | 317,228 |
| Lean native-file full | 228,722 | 313,772 |

The lean std feature adds 16,796 linked bytes but 69,200 file bytes; the native
control adds 7,960 linked bytes but 65,600 file bytes. Final sections show a
65,536-byte mapping/alignment boundary shift, plus respectively 3,664 or 64 bytes
of rodata growth. This is not another 64 KiB of std code. It still matters to the
stored image and partition budget, and smaller code changes may not cross back
over the boundary. Relative to C full, ordinary lean Rust's file is 70,248 bytes
larger, despite the 21,264-byte linked-payload difference.

## Implication for NXRS and next work

The current evidence supports keeping NXRS's own composition and ownership
layers small and using ordinary std on qualified targets. It does **not**
support a blanket claim that ordinary std adds negligible flash, RAM and CPU
cost compared with C. The measured linked-flash cost is material even under
the lean policy; CPU equivalence remains unmeasured.

The proposed std/backend reachability experiment preserves the ordinary
application API. Fixed valid file options should ideally specialize
without retaining invalid-option custom-error vtables and Unicode formatting.
A candidate separates pure flag classification from allocation of an invalid
option's error, while preserving path validation order and observable error
semantics. This is a hypothesis requiring a separate controlled source patch,
not an already measured saving. The completed production gate above declines
that candidate for the current product because independent roots retain its
proposed shared dependencies. Simply replacing custom errors with static ones
changes `get_ref`, `into_inner` and downcast behavior.

The second target is startup/cleanup retention: examine the raw-OS error
formatter pointer and cold Once/thread paths, while preserving their lifecycle
and concurrency behavior. Any proposed elimination must be independently
qualified. The 9,336-byte floor and the 3,092-byte residual feature gap have not
been shown to be unavoidable, and have not been shown eliminable either.

If negligible overhead is a hard product requirement, these gaps remain open
engineering issues. The native-file control supplies a useful target and causal
evidence, not a reason to replace the normal programming model with application
POSIX wrappers. Improvements should be demonstrated with std-preserving target
controls before being claimed for NXRS.

The original production aiding growth is a separate comparison with a different
shared dependency graph. Neither the isolated panic-policy saving nor the
native-file saving can be directly subtracted from it. The completed production
rebuild and its retain/drop decision are linked above. Physical timing remains
separate qualification work; no std patch was built or adopted by that gate.

## Reproduce the retained calculations

Extract the referenced artifact into `evidence/`, then replay its original report
and the published read-only calculations. No compiler or emulator is needed for
these steps:

```sh
python3 -B evidence/target/source/tests/gnss-language-comparison/cost.py report --out evidence/target
python3 -B tests/gnss-language-comparison/cost_attribution.py --evidence evidence/target --out target/gnss-cost-analysis/cost-attribution.json
python3 -B tests/gnss-language-comparison/inspect_cost_details.py --accounting target/gnss-cost-analysis/cost-attribution.json --out target/gnss-cost-analysis/cost-details.json
```

The later report/calculation commit does not change the measured firmware
sources, profiles or build/runtime tools. The measurements remain explicitly
tied to `ffca835a5a4df82768fcf231beb945fc2ba61eb9`. The complete sixteen-case
tables, overlays, toolchains, per-case observations and ELF/map/disassembly
artifacts are retained in the referenced CI artifact.
