# GNSS aiding application cleanup

The matched production release pair saves **4,824 linked bytes**, with no change
in static RAM. The original aiding image uses 827,864 linked bytes; the cleanup
uses 823,040. This removes **21.7% of the previously measured aiding increment**,
reducing it from 22,208 to **17,384 bytes** under the same release policy.

The paired runtime qualification also passed. The exact tested cleanup commit
has been added to [draft PR #523](https://github.com/yongkyuns/nxrs/pull/523).
The measured allocator-layout difference below remains an explicit limitation;
this is not a claim of identical runtime resource behavior.

## Production change

The candidate modifies only two Rust files: 13 additions and 7 deletions.

- `service/navigation/src/aiding/artifact.rs` adds `#[inline(never)]` to
  `ArtifactDownload::poll` and `ArtifactCache::{save, load}`. Their signatures
  and operation bodies do not change.
- `app/motion-tracker/src/communications/aiding.rs` matches the coordinator state
  by mutable reference. Waiting/inactive states stay in place; ready time copies
  its existing `Copy` value. The artifact branch still takes ownership immediately
  before submission and restores the returned allocation on `Busy`.

The source is byte-identical to the earlier combined outlining/borrowing
experiment. There are no new public APIs, protocols, workers, queues, buffers,
dependencies or OS adapters. Normal `std` and the existing download/cache path
remain in use. The experiment scripts are isolated on the measurement branch;
they are not included in the production cleanup commit.

The actual change is [e54f1fc6](https://github.com/yongkyuns/nxrs/commit/e54f1fc6abc2959056d0f47c40fc16470fc2688a),
parent [e2f6adc7](https://github.com/yongkyuns/nxrs/commit/e2f6adc72df5044b6c2219feeff1be28158ff146).
The candidate tree is `041a7a2bae6489423313d3b83889ae3057937bb5`; the parent tree
is `e166b482d2744ab0b666411d3c8e5bea204263f4`.

## Release footprint

| Measurement, bytes | Before cleanup | After cleanup | Change |
| --- | ---: | ---: | ---: |
| Linked code and initialized data | 827,864 | 823,040 | **−4,824** |
| Resident static RAM | 160,268 | 160,268 | **0** |
| Unpadded `nuttx.bin` | 920,272 | 920,288 | +16 |

Both immutable sources were rebuilt from clean checkouts at the same path, with
the unchanged `m5stack-cores3-stamp-catm` profile and this command:

```sh
cargo nxrs build --app motion-tracker \
  --profile m5stack-cores3-stamp-catm \
  --trace-only-backtrace --panic-immediate-abort \
  --out target/gnss-std-production-build --clean
```

The effective policy is size optimization, fat LTO, app optimization `s`, debug
metadata level 0, immediate panic abort and no probe/diagnostic features. All 17
matched build-input receipts are byte-equal between the pair. The comparison
also checks exact source trees, the two reviewed source hashes, final Xtensa
executables, fresh compilation/linking and the retained artifact hashes.

The new baseline reproduces the preceding release study's source, 22 retained
source/build/size records, section sizes and final function records. Its complete
`.flash.text` payload is byte-identical to that study, SHA-256
`6c3fd6761069590380ef47c4f1bc070e8f0c16a46344ec345733d7d7c68977ac`.
This connects the new cleanup comparison to the earlier 805,656-byte pre-aiding
image: `823,040 − 805,656 = 17,384`. It is a bridge between two internally matched
pairs, not a third build in this run. Same-size timestamp/data contents can differ
across builds; whole binary identity is not claimed.

## Exact savings ledger

| Allocated contribution | Change |
| --- | ---: |
| Named flash function bodies | −4,873 B |
| Text outside named function ranges | 0 B |
| Flash literal pools | +24 B |
| Text alignment padding | +9 B |
| Read-only data | +16 B |
| Other allocated initialized sections | 0 B |
| **Linked flash total** | **−4,824 B** |

The communications function shrinks by 7,345 bytes. The three newly separate
download/cache bodies total 2,435 bytes; two separately emitted allocation/file
helpers add 41 bytes. Unchanged native Bluetooth initialization shrinks by 4 bytes
through linker relaxation. Thus the net named-body change includes all newly emitted
callees; it does not count only the caller's shrinkage. Function names locate
emitted code, including inlined library code, and do not isolate language cost.

The complete `.flash.text` section shrinks by 4,840 bytes, while `.flash.rodata`
grows by 16 bytes: download-poll input +32, cache-save input +16, communications
input −28 and rodata alignment −4. Full payload comparisons against the final binary confirm
that text still begins at file offset `0x20000` and rodata at `0xd0000` in both
images. Reduced text leaves a larger alignment gap, so file length grows by the
16 bytes at the end. **The linked-code saving and binary-file-length change are
different measurements.**

The earlier policy measured a 4,564-byte saving for the same source control.
The applicable saving for this release policy is the newly measured 4,824 bytes;
the earlier number is not assumed to transfer across policies.

## Source and host qualification

Each source passed the existing suites: 59 application library tests, 13
navigation aiding tests, 40 architecture regression tests and 32 HAL boundary
tests, plus Rust formatting and the architecture audit. Existing tests directly
force `Busy` and check original payload pointers and time estimates, pending
completion, receiver UTC, late replies, retry budgets, interrupted transfers,
cache validation and failed replacement cleanup. No implementation-mirroring
tests were added for the structural cleanup.

Both release builds passed the ABI gate: 134 compatible witnesses and one known
unsupported raw `SIG_IGN` witness, with no errors. Both passed the static
windowed-stack code guard. These checks do not imply general signal API or
physical hardware qualification.

The returned-error, cancellation and drop paths retain their existing behavior.
There is a narrow difference after a hypothetical caught panic in the private
time `submit` or `completion` call: the old dispatcher temporarily held `Done`,
whereas the new dispatcher retains `Ready` or `Pending`. The actual caller does
not catch and reuse this object; the firmware target uses panic abort. Artifact
submission retains its original take-and-`Done` behavior. No supported recovery
path relies on the old intermediate state. See the retained source review for
details; universal equivalence after caught panic and reuse is not claimed.

## Runtime qualification

Both sources passed the existing **12 aiding cases / 13 tracker sessions**:
valid, unavailable, wrong pin, truncated, delayed, receiver UTC, PPP loss, live
orbital data, predicted orbital data, malformed artifact, truncated artifact and
artifact source loss. The predicted case runs twice, selecting another day's
records from the retained cache and obtaining only a fresh time sample in the
second session. Malformed/partial data did not reach the receiver UART.

Actual orbital UART bytes, frame ordering, query protocols/counts, seed counts,
cache-day selection and receiver configuration writes match between sources.
The normalized observation hash is identical:
`693102b8847692dab612704721a06fc67690d9d11f52711d41eb7abc2fde0ba2`.
Each clock-dependent UTC seed independently passed the unchanged source-interval
oracle; its bytes are not expected to match between separate runs. Target cases
do not deterministically force private submission `Busy`; the explicit host
fixtures and source review cover that path.

Each revision also passed 21 aiding fixture host tests, 9 coexistence fixture
host tests, the existing full-rate export/restart checks, zero sequence gaps,
continued BLE/USB/collector operation, and deliberate 256-byte stack-guard
corruption detection. Both runtime images passed their footprint, ABI and
windowed-stack gates. Fifteen runtime input receipts and all non-source
provenance match; seven retained frontend receipts per image verify, including
the executed image and its matching ELF.

These builds use the existing `esp32s3-qemu-tracker-coexist` profile, the existing
`probe` feature, fixture device sources and the same explicit immediate-abort /
trace-only panic policy on both sources. Their absolute sizes are separate from
the uninstrumented product measurements above.

### Observed resources and continuity

| Export/restart observation | Baseline | Cleanup | Existing gate |
| --- | ---: | ---: | ---: |
| Maximum BLE service gap | 29,000 µs | 29,000 µs | ≤100,000 µs |
| BLE capture high-water | 282 samples | 296 samples | <512 samples |
| Free heap after restart/export | 252,112 B | 252,112 B | Stable across three checked cycles |
| Largest free heap block | 129,576 B | 114,472 B | ≥20,480 B |
| Reported lifetime maximum allocated heap in this fixture | 217,736 B | 217,736 B | Observational, not an aiding-specific peak |
| Lowest free stack margin in aiding cases | 21.7% | 21.9% | ≥15%; warning below 20% |
| Lowest free stack margin in export cases | 22.9% | 22.9% | ≥15%; warning below 20% |

**The candidate has a 15,104-byte smaller largest free block in this paired
run.** All five retained post-export/restart heap snapshots show the same values
within each boot. Total heap size, live allocated bytes, total free bytes,
lifetime maximum allocated bytes and allocated-node count match; the candidate
has 14 free nodes instead of 13. This is a real difference in free-heap layout,
without growing live allocation usage across the checked cycles. It is not
dismissed as noise. One boot of each source cannot establish its cause or prove
that the cleanup is runtime-memory-equivalent. The candidate remains 93,992
bytes above the fixture's contiguous-block floor, so this does not fail the
existing adoption gate.

The capture high-water also rises by 14 samples, remaining 216 below capacity.
These wall-clock runs do not have identical scheduling/load realizations, and
the measurements do not establish a causal improvement or regression in CPU
cost or physical latency. No additional allocation or changed allocation
lifetime was introduced by the reviewed source patch.

For the aiding corpus, the smallest reported `motion_tracker` margin is
3,400/15,672 B in the baseline and 3,448/15,720 B in the candidate. Those two
aggregate rows select different scenarios: predicted run 1 versus live. The
usable capacities match for corresponding scenarios, and the configuration is
unchanged. `tracker-links` retains at least 11,748/23,328 B before and
11,908/23,328 B after; GNSS retains 1,080/4,376 B before and 1,064/4,376 B after.
The separate export run observes a 244-byte higher `motion_tracker` touched
peak in the candidate, leaving 3,720/15,864 B free (23.45%). Thus individual
stack observations are not identical or uniformly better. These are observed
touched-stack margins, not worst-case stack bounds.

The export fixture's heap snapshots do not measure peak heap while a maximum
orbital payload and TLS are active. QEMU wall-clock observations also do not
establish physical receiver timing, UART latency, CPU cycles or energy use.
The cleanup is retained because the actual source, behavior and existing
resource-budget gates passed, with these limits preserved.

## What this establishes

This is a measured reduction in the existing aiding implementation under the
pinned compiler. It preserves the generic application/HAL boundary and normal
`std` APIs. The remaining 17,384 bytes are not established as minimal, and the
standalone Rust/C baseline and excess-increment findings remain unresolved.
This result does not establish negligible std overhead across NXRS.

These sources are the PR #523 / PR #505 stack. They are not an integration with
the newer, divergent `main`. Live-provider data, physical UART behavior,
receiver acceptance, clock quality, TTFF and energy remain separate device
qualification. Cached predicted reuse in the fixture covers tracker restart
with retained tmpfs, not power-loss durability.

## Reproduction and evidence

Measurement commit: `f3114409b4036b304a9931db9d7beb7acb91c11a`.
Measurement tree: `1f438f21c828b889d5068c0ce55e9fe9fe864b97`.

- [Workflow 46339923330](https://github.com/yongkyuns/nxrs/actions/runs/46339923330).
- [Successful release job 141588909727](https://github.com/yongkyuns/nxrs/actions/runs/46339923330/job/141588909727).
- [Release artifact 15341442638](https://github.com/yongkyuns/nxrs/actions/runs/46339923330/artifacts/15341442638):
  123 files, 16,542,634 bytes; archive SHA-256
  `2d07431fa11ad571e5504dc732ee432c22db24a9848de4d4bb308c0efa169906`.
- Replayed release comparison SHA-256:
  `b248c2e8d4d5f8e746898e6cd7786749d0520eda8772811db7266372e26b573f`.
- [Successful runtime job 141588909408](https://github.com/yongkyuns/nxrs/actions/runs/46339923330/job/141588909408).
- [Runtime artifact 15342806607](https://github.com/yongkyuns/nxrs/actions/runs/46339923330/artifacts/15342806607):
  134 files, 9,579,625 bytes; archive SHA-256
  `e57e9ac585e9229e7100c99a7c99641ee0f31b39ae6dd8be42373a071a6214e3`.
- Replayed runtime comparison SHA-256:
  `e7935c9530da227ca59d1ee34a9bde214f8cee0370dfd1fe357f3aace271ca65`.
- [Previous release result](https://github.com/yongkyuns/nxrs/blob/fb49d597c83c51074c130e27af312619a745d99a/tests/experiments/gnss-std-production/RESULTS.md).

The artifact retains final ELFs, binaries, maps, symbols, safe disassembly,
source trees, effective configurations, provenance, helper source/hashes and
logs. Its ZIP digest, helper/artifact hashes and exact report replay verify.
The existing read-only ELF/map accounting replay is byte-identical to CI.
The runtime comparison replay is also byte-identical. Supporting retained
calculations are linked in this directory: [release comparison](release-comparison.json),
[ELF/map accounting](release-accounting.json), [runtime comparison](runtime-comparison.json),
[runtime provenance](runtime-provenance.json), [cross-run bridge](previous-release-bridge.json),
[map/layout detail](release-map-layout.json), [source review](SOURCE-REVIEW.md),
[runtime resource review](runtime-review.md) and [verification identities](verification.json).

The branch workflow runs `build/run.sh` and `runtime/run.sh` after provisioning
the pinned environment. The runtime runner requires remote GitHub Actions and
does not authorize local emulator execution. Pure Python report/accounting
replay reads retained evidence and does not execute firmware.
