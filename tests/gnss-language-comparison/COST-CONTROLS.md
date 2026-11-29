# Avoidability of the isolated Rust cost

This follow-up measures which parts of the qualified Rust/C image difference
can be avoided. It changes only this experiment and its workflow. The production
GNSS implementation, HAL, std patches and default platform profiles are unchanged.

The reference measurement and its scope are in [RESULTS.md](RESULTS.md). Its
6,608-byte incremental difference is specific to that program, baseline,
toolchain and diagnostic policy. It is not an intrinsic Rust language cost.
The pinned-source findings are in [STDLIB-SOURCE-AUDIT.md](STDLIB-SOURCE-AUDIT.md).

## Matrix

Every target image uses the existing frontend, pinned toolchains, native
configuration, fixture runner, final-image accounting and independent 61-case
oracle. The original four images are rebuilt as contemporaneous controls.

| Images | Change being measured |
| --- | --- |
| `c-base`, `c-full`, `rust-base`, `rust-full` | Original four controls, unchanged |
| `rust-full-borrow` | Borrow the immutable 24-byte time sample in three private methods |
| `rust-full-outline` | Keep download, cache load and cache save as separate functions |
| `rust-full-structure` | Both structural changes above |
| `rust-full-stdloops` | Explicit exact-I/O loops over the same `std::fs::File` |
| `rust-full-std-combined` | Structural changes plus the std file loops |
| `rust-full-nativefs` | Rust file ownership and loops over native file primitives, reusing incoming C-string paths |
| `rust-full-native-combined` | Structural changes plus the native file control |
| `rust-lean-base`, `rust-lean-full` | Original Rust programs with immediate abort selected |
| `rust-lean-structure`, `rust-lean-std-combined` | The corresponding std-preserving source controls with immediate abort |
| `rust-lean-nativefs` | The native filesystem control with immediate abort, isolating the filesystem/panic-policy interaction |

There are 16 target images. The 11 distinct programs run on the host first;
the five lean-policy images repeat already tested programs and qualify the
target-specific policy separately. Host success does not qualify immediate
abort. All full target images must have the same logical observations as the
C full control and pass the independent oracle.

## Equivalent source controls

The structural edits are documented in
[STRUCTURE-CONTROLS.md](STRUCTURE-CONTROLS.md). They retain bounds checks,
checked arithmetic, ownership, allocation limits, validation and transaction
semantics. Savings from combined edits are measured, never added together
from separate controls.

The explicit std file loops preserve partial reads/writes, EINTR retries,
short-EOF handling and zero-write failures. They retain `File`, `Path`,
`io::Error`, std open/rename/remove/sync and file ownership. The pinned std's
`read_exact` and `write_all` already use nonallocating static EOF/zero-write
errors: this control tests generated code, not removal of those allocations.

The native file control keeps all behavior in Rust: a private non-cloneable
owner closes the descriptor once, Rust implements exact-I/O loops, and Rust
still implements all cache and aiding logic. `native-file.c` only translates
native headers and scalar syscall/error values. Its complete linked cost is
charged to the full variant. It preserves `O_CLOEXEC`, mode 0666, create-new
semantics, open/fsync EINTR retries, and single-attempt close/rename/unlink as
in the pinned std implementation. `Vec`, bounds checks and `std::io` for the
scripted source/UART remain.

This native control uses paths already guaranteed to be C strings by the
fixture ABI. It measures a narrower API and representation, not a drop-in
portable public-std replacement. It does not isolate all `io::Error` costs.
Neither its savings nor its residual can be called the universal std tax.

## Separate panic-policy controls

The original benchmark explicitly selects `trace-only-backtrace=true` and
`panic-immediate-abort=false`. The frozen frontend already defaults to
immediate abort when diagnostic tracing is not explicitly requested. Current
CoreS3 also selects that lean default through its ordinary profile. Therefore
the original 44,976-byte Rust baseline difference must not be described as
the unavoidable startup cost of the normal lean configuration.

`cost-lean-profile.toml` is checked byte-for-byte to differ from the original
profile only in `panic-immediate-abort=false` becoming `true`. This keeps the
native configuration and build path fixed, but changes the Rust panic contract:
message/hook/backtrace work is bypassed. The lean baseline is measured directly;
lean feature increments subtract `rust-lean-base`, never the diagnostic
baseline. These savings are reported as a policy choice, separately from
same-policy source changes. The ordinary 61-case corpus covers handled failures;
it does not claim to validate arbitrary panic diagnostics.

The lean native-file control matters because diagnostics can already retain
formatting machinery that later APIs also need. A smaller baseline can therefore
make an API's incremental cost larger. Measuring both full images prevents that
shared code from being mistaken for eliminated overhead.

## Retained evidence and interpretation

`cost.py` reuses the original build, runtime and report checks. Each variant is
compiled at the original source/profile paths and binary name. Exact overlays,
diffs, source hashes, effective compiler/profile provenance and original-file
restoration are checked and retained. The common runner/observer emitted code,
native configurations, final Rust ABI checks and windowed-stack checks must
remain qualified. The workflow retains formatted copies without silently
formatting measured inputs.

For each policy, report complete linked flash, static RAM, payload ownership,
sampled heap and task stack watermarks. Use full-minus-matched-baseline for
incremental costs. Do not treat image padding as executable bytes, add
overlapping optimization savings, or infer hardware latency from QEMU timing.
Rust/LLVM versus C/GCC remains a backend confounder. The installed-tool
inventory records whether a potential alternative compiler exists; presence
alone is not qualification.

Run the existing pinned-tool setup, then:

```sh
python3 tests/gnss-language-comparison/cost.py host --out target/gnss-cost-evidence/host
python3 tests/gnss-language-comparison/cost.py target --out target/gnss-cost-evidence/target
python3 tests/gnss-language-comparison/cost.py run --out target/gnss-cost-evidence/target
python3 tests/gnss-language-comparison/cost.py report --out target/gnss-cost-evidence/target
```

The branch workflow is `.github/workflows/gnss-std-cost.yml`. A final conclusion
requires its retained target evidence; hypotheses in the source audit are not
measured savings. No production optimization is automatically adopted by this
experiment.
