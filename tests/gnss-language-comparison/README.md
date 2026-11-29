# GNSS aiding: isolated Rust and C comparison

This experiment measures equivalent aiding transactions in four complete
ESP32-S3/NuttX images. It is separate from the production implementation in
PR #523 and makes no HAL or service changes.

See [RESULTS.md](RESULTS.md) for the recorded qualified measurement, its exact
source revision, complete evidence artifact and reproducible byte attribution.
The follow-up [COST-CONTROLS.md](COST-CONTROLS.md) separates source changes that
retain std, narrower native filesystem APIs, and the existing lean panic policy.
Its completed measurements and implications for NXRS are in
[COST-RESULTS.md](COST-RESULTS.md).

| Control | Language | Included behavior |
| --- | --- | --- |
| `c-base` | C | Common fixture and observation runner |
| `c-full` | C | Runner plus the complete scoped aiding transaction |
| `rust-base` | Rust | Rust startup plus the same runner |
| `rust-full` | Rust | Rust startup, runner and the same transaction contract |

The transaction downloads a bounded artifact through partial reads/writes,
owns its payload, saves or loads a CRC-protected predicted-data cache, validates
every UBX record before transmission, generates fresh initial time, selects
the applicable predicted day, and injects frames with pacing, deadlines,
cancellation and partial-frame quarantine. File operations use real tmpfs on
the target. Rust uses `std::io`, `std::fs`, a `Vec` owner and `Drop`; C uses
POSIX file operations, one zeroed payload allocation and explicit cleanup.

The common C runner supplies scripted I/O, logical time, files and observations.
It implements no aiding parser, CRC, date selection or transaction policy.
The full behavior and timing rules are frozen in [CONTRACT.md](CONTRACT.md).

## What the numbers mean

The primary quantity is:

```
(Rust full - Rust baseline) - (C full - C baseline)
```

This estimates the extra cost of this Rust pipeline and its newly retained
library/compiler code after subtracting each language's baseline. The report
also gives `Rust baseline - C baseline` and `Rust full - C full`, so a fixed
Rust startup cost cannot be mistaken for the cost of adding a feature to an
existing Rust application.

All totals come from complete final target ELFs using the repository's ESP
image accounting. Linked flash, resident static RAM and unpadded binary length
are reported separately; binary padding can hide or amplify changes in code.
Symbols, allocated sections, disassembly and linker maps are retained.

The target uses the supported Rust/LLVM and C/GCC toolchains. Consequently this
compares practical language/library/implementation/compiler combinations, not
a universal or same-backend language tax. TLS/provider HTTP/radio setup,
workers, cross-thread HAL mailboxes and normal NAV/PPS handling are outside
the isolated transaction. The result cannot by itself apportion the whole
production aiding size increase.

## Behavioral qualification

`corpus.py` independently constructs byte fixtures with Python `struct`,
`zlib` and `datetime`. `oracle.py` checks exact requests, injected UART bytes,
cache bytes, expected failures, timestamps, ABI layout, payload ownership and
per-turn I/O bounds. Agreement between the Rust and C programs alone is not
accepted as correctness.

The corpus includes historical live data, predicted cache reuse on a later
day, 32 satellites, a 64 KiB payload, invalid suffixes, malformed cache records,
Busy retention, short I/O, EAGAIN/EINTR, allocation failure, cancellation,
timeouts and UART loss during a frame. The historical fixture is taken from
the existing `driver/ubx/src/tests/fixtures/` asset, whose provenance and BSD
license are retained with the evidence. It is not evidence of current orbital
validity or time-to-first-fix performance.

Host execution is an early functional gate. The same oracle must then pass
for all four exact target images in separate QEMU boots. Native controls are
checked for accidental retained Rust code, configurations are matched, and
the Rust target ABI/windowed-stack checks run on final ELFs.

Payload allocation counts are exact for the explicit payload owner. Heap
peaks are sampled and can miss transient allocations. Task stack watermarks
are cumulative and include the common runner. Instrumented execution times
are retained per case, but are not physical receiver or hardware latency
measurements.

## Reproduce

The branch workflow `.github/workflows/gnss-language-comparison.yml` installs
the existing hash-verified toolchains and runs these stages:

```sh
python3 tests/gnss-language-comparison/corpus.py --check
python3 tests/gnss-language-comparison/build.py host --out target/gnss-language-evidence/host
source target/qemu-tools/environment.sh
python3 tests/gnss-language-comparison/build.py target --out target/gnss-language-evidence/target
python3 tests/gnss-language-comparison/run.py --evidence target/gnss-language-evidence/target
python3 tests/gnss-language-comparison/report.py --evidence target/gnss-language-evidence/target
```

Rust target builds go through `cargo nxrs build`. Native C builds use the
existing service-footprint counterpart builder. Both use size optimization
and the same native callback boundary. QEMU execution is a separate CI step.

The `gnss-language-comparison` artifact retains source hashes, compiler
versions, build commands, four ELFs/maps/binaries/configurations, observations,
full console transcripts and independent oracle results. `comparison.md` and
`comparison.json` contain the measured totals and incremental comparisons.
