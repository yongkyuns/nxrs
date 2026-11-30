# GNSS aiding integration: footprint and fixture allocation

The controlled production build in run 46352413353 adds **47,576 bytes of
linked flash and 192 bytes of static RAM** for the complete aiding stack against
current main. This report records that build comparison and the fixed fixture
budgets allocated to the feature. It does not record complete runtime or physical
qualification. The integrated maximum-payload replay subsequently found the
heap allocation failure recorded below; see
[PR #529](https://github.com/yongkyuns/nxrs/pull/529) for current runtime results.
Physical receiver and board qualification remains separate.

## Source and retained evidence

The comparison ran in [ESP32-S3 QEMU run 46352413353, job 141628828987](https://github.com/yongkyuns/nxrs/actions/runs/46352413353/job/141628828987).
The build, matched-input checks, ABI checks and windowed-stack checks passed.

| Source | Commit | Tree |
| --- | --- | --- |
| Main baseline | `33135690a096974ad1d6121109f61628cc9715b1` | `0dd9ce3fb894dc5b90f2fd2a449293c67d9b19b5` |
| PR head | `3ee96460d8b237876dca68a53f268a1ed707e936` | `6da1f1f4c0396ce184dafacfa1a3dae2441076f2` |
| CI merge checkout | `ac394a4357dc0bb831fe7e84181ac44df37834c1` | `6da1f1f4c0396ce184dafacfa1a3dae2441076f2` |

The CI checkout has the baseline and PR head as parents. Its tree is identical
to the PR head. Both retained `source-tree.txt` manifests were checked against
the corresponding Git trees.

The [aiding-footprint-comparison artifact](https://github.com/yongkyuns/nxrs/actions/runs/46352413353/artifacts/15348265091)
has ID **15348265091** and archive SHA-256
`26c1a813f0479ff9433ce8733c759e56335637f5aee1e111cef37542c4da6b92`.
It contains both ELFs, unpadded images, maps, section and symbol listings, source
manifests and diff, build logs, ABI reports, configuration receipts, generated
native inputs, provenance, `measurements.json` files and `comparison.txt`.

| File | Baseline SHA-256 | Candidate SHA-256 |
| --- | --- | --- |
| `nuttx/nuttx` | `dfb17f2aff0593c85bf848923140d7e1cdec9e6863911977a9473bd9973894f0` | `c341135c04c249b642ddbb2bdfe3b0514db5f8e73aef68386d952f9a93dd6087` |
| `nuttx/nuttx.bin` | `1977bd7eb5d270c8b3b0fd366d813bcae9a3b7b14667d7409d1b2f794846d554` | `1c0e0715ffde96147476f877c5a050692ac78fe402407822e6bd5e3703404317` |
| `nuttx/nuttx.map` | `ec0a1a75c881e96309e8135b8d538d5b338aa128713aff5c1418c2cd0414f19d` | `42d5ed6c12af0c7e57cf85caaf2fc7153acb855428eccf7f26a47fdc1a032278` |

The temporary paired-build job was removed after retaining these results. Its
complete procedure remains in the
[measured revision's workflow](https://github.com/yongkyuns/nxrs/blob/3ee96460d8b237876dca68a53f268a1ed707e936/.github/workflows/nuttx-qemu.yml).

## Matched production build

Both cases used the same checkout path and output path, with a clean build for
each revision. From the repository root, the recorded commands were:

```sh
cargo nxrs fetch tls
cargo nxrs build --app motion-tracker \
  --profile m5stack-cores3-stamp-catm \
  --trace-only-backtrace --panic-immediate-abort \
  --out target/aiding-footprint --clean
```

The host build frontend used Rust 1.100.0. The pinned Xtensa compiler was Rust
1.100.0-nightly `860c29730` / LLVM 23.1.2, with ESP GCC 16.2.0
`esp-16.2.0_20261109`. Both cases selected NuttX
`4268617f28ad0ed7e900a081ea1b33c9347458b3` and apps
`3c772ea35b9245972e18999828f7b533e6fc57cc`.

The comparison required byte equality for 15 environment and configuration
receipts, including commands, paths, submodules, effective configuration,
native context, requested Kconfig, toolchain downloads, target specifications,
board source and patch inputs. It also checked resolved profile semantics,
the full provider/package/feature selection, generated native configuration
contents and provenance. Neither case enabled the application probe feature.

Source-derived identities were retained separately: the application manifest
hash, configuration receipt identities and the produced acquisition native
archive changed. Their selected inputs and generated configuration still had
to match. These source and output hashes were not mistaken for independently
selected build settings.

## Production measurements

| Metric | Baseline (B) | Candidate (B) | Change (B) |
| --- | ---: | ---: | ---: |
| Linked flash | 874,700 | 922,276 | +47,576 |
| Static RAM | 161,140 | 161,332 | +192 |
| Unpadded image | 985,312 | 986,152 | +840 |

| Allocated section | Baseline (B) | Candidate (B) | Change (B) |
| --- | ---: | ---: | ---: |
| `.flash.text` | 726,580 | 773,124 | +46,544 |
| `.flash.rodata` | 67,808 | 68,648 | +840 |
| `.dram0.data` | 20,520 | 20,712 | +192 |

Accounting uses [the existing ESP-IDF section helper](../rtos_harness/images.py).
Linked flash excludes NOBITS and linker padding. Static RAM includes resident
IRAM, DRAM, BSS and noinit storage once, excluding unused heap and aliases.
Image length includes packaging alignment. Both builds place `.flash.rodata`
at file offset 917,504, so the additional text fits before the same aligned
rodata location. The 840-byte image change does not replace the 47,576-byte
linked-flash measurement.

This baseline contains the current service ownership and clock policy, but
does not contain the earlier GNSS injection and time-source/cellular aiding
stack. Earlier roughly 20 KB orbital-only comparisons used
[`ddc455aac1baeb3e993d7c8e16b7034806af356c`](https://github.com/yongkyuns/nxrs/commit/ddc455aac1baeb3e993d7c8e16b7034806af356c),
which already contained that foundation. The current measurement covers the
whole integrated feature. Subtracting the earlier orbital-only result from
this total would not isolate an integration regression.

## Function attribution and filesystem scope

The table below groups distinct ELF `FUNC` ranges contained in allocated
executable sections, deduplicating aliases with the same address and size.
Function bodies include inlined callees; changes to closure numbers do not
establish new functionality. The retained ELF and symbol listings allow this
accounting to be checked with `readelf -W -s --demangle`.

| Function group | Net change (B) |
| --- | ---: |
| Communications, including inlined work | +19,379 |
| GNSS owner worker functions, including inlined work | +6,409 |
| Other GNSS/UBX functions | +8,665 |
| Standalone navigation aiding/cache functions | +3,796 |
| Tracker clock functions | +1,390 |
| Firmware entry | +1,374 |
| Tracker runtime | +849 |
| Named standard filesystem/path functions | +675 |
| Dashboard functions | +5 |
| Other named functions | +2,736 |
| Total distinct function growth | +45,278 |

The remaining 1,266 bytes of executable-section growth lie outside those
function ranges, including literal pools and alignment. `communications::serve`
accounts for 18,162 bytes within the communications group. Its body and the
GNSS worker combine the time-aiding foundation with orbital handling. Symbol
names cannot divide that inlined work into independent feature costs.

Directly named orbital/cache functions total 5,608 bytes, including 1,413 bytes
for cache load/save. These are subsets of the groups above. The clock export
contributes 1,390 bytes and the communications hint setter contributes 250
bytes. The source and symbol review found no unrelated large dependency,
duplicate dashboard implementation or extra permanent worker to remove.

The existing standard-library components below were already retained by main:

| Component | Baseline (B) | Candidate (B) |
| --- | ---: | ---: |
| `OpenOptions::_open` | 127 | 127 |
| Unix file-open body | 467 | 467 |
| `StringError` methods | 1,198 | 1,198 |
| Unicode functions | 594 | 594 |
| Unicode tables | 3,038 | 3,038 |

The 675-byte filesystem/path row counts named function changes; it is not a
complete causal filesystem estimate because callers contain inlined work.
Neither the whole-feature total nor the earlier orbital-only measurements
establish a roughly 20 KB incremental `std::fs` cost in this application.

## Initial fixture failures

The ordinary target job
[141628828667](https://github.com/yongkyuns/nxrs/actions/runs/46352413353/job/141628828667)
built the upload fixture and failed its linked-flash ceiling:

| Upload fixture metric | Measured (B) | Original limit (B) | Original margin (B) |
| --- | ---: | ---: | ---: |
| Linked flash | 790,436 | 786,432 | -4,004 |
| Image | 818,736 | 835,584 | +16,848 |
| Static RAM | 101,564 | 104,448 | +2,884 |

Before this failure, target/ABI/preemption checks, BMI270 GPIO/FIFO tests,
one-IMU tracking and log rotation, two clean tracker session exits, the periodic
clock contract, and the modem-image build passed. PPP recovery, coexistence,
BLE/map and aiding runtime steps were skipped after the size failure. The
[retained target artifact](https://github.com/yongkyuns/nxrs/actions/runs/46352413353/artifacts/15348140256)
has SHA-256
`5f796825fb3aaac53cf92e1217ccbf86c75c57f630fb1a3e004370f246018b49`.

The separate maximum-payload memory fixture also stopped at its initial size
gate in [run 46352506494](https://github.com/yongkyuns/nxrs/actions/runs/46352506494),
before runtime qualification. Its source was
`520e1bfe80fea7c3734b53fe3429cc13585da815`, directly based on product head
`3ee96460d8b237876dca68a53f268a1ed707e936`. Compilation, ABI and windowed-stack
checks passed. The fixture adds the probe feature and native heap observation
to the coexistence profile; these measurements are not a controlled subtraction
from the production CatM pair or a substitute for the ordinary coexistence run.

| Instrumented coexistence metric | Measured (B) | Original limit (B) | Original margin (B) |
| --- | ---: | ---: | ---: |
| Linked flash | 766,792 | 737,280 | -29,512 |
| Image | 840,728 | 786,432 | -54,296 |
| Static RAM | 149,372 | 151,552 | +2,180 |

Its [artifact 15346633732](https://github.com/yongkyuns/nxrs/actions/runs/46352506494/artifacts/15346633732)
has SHA-256
`ce049e9e20ccaded97d83c290bd01d4cbd060be8bfa1fc9325de3504f7c413a6`;
the ELF SHA-256 is
`7b35425b9a4a989626f5eead92e80c0e752b59e67dcee353c8f7f4cb0b00d556`.
The failed original limits remain part of the evidence.

## Integrated maximum-payload allocation failure

[Run 46354471653, job 141635233743](https://github.com/yongkyuns/nxrs/actions/runs/46354471653/job/141635233743)
replayed that exact compiled image while retaining its failed size receipt.
The runtime check also failed. Immediately before the 65,536-byte response body
was admitted, the native snapshot contained:

| Heap measurement | Bytes |
| --- | ---: |
| Total | 288,488 |
| Used | 233,264 |
| Free | 55,224 |
| Largest free block | 55,200 |

The target reported `motion-tracker relay: out of memory` on both bounded
attempts. No full body allocation, fresh seed or orbital frame was observed.
The first target connection closed about 210 ms after the first response chunk;
the later attempt failed in the same way. Both IMUs and console reporting
continued through the observed failure. Those observations do not qualify
maximum-payload injection, held-body stack use, teardown, or interrupted-body
recovery.

Compared with the older aiding revision's pre-header state, used heap increased
by 22,208 bytes and total heap decreased by 1,024 bytes. Current main's
[capture pool](../../shared/messaging/src/pooled.rs) retains its storage while
export is inactive. Its scalar/index arrays alone occupy
`512 × 36 + 3 × 512 × 2 = 21,504` bytes, before shared control and allocator
overhead. The older revision allocated its export queue only after export
started. Its successful maximum-payload replay therefore cannot establish
the integrated revision's memory margin.

The replay's [artifact 15348006974](https://github.com/yongkyuns/nxrs/actions/runs/46354471653/artifacts/15348006974)
has archive SHA-256
`c5f9fcbb89faedd883e823bd4aaa27bd4ffc7ced972028235447bb0380da3cb4`.
It retains the compiled image, source identities, failed size receipt, raw
console and TCP observations, partial memory report, and separate failed
footprint/runtime statuses. The replay source is
`b7e6b60f7092d60fd5a88d0d625a0de47aafdf31`; the product remains pinned to
`3ee96460d8b237876dca68a53f268a1ed707e936`.

The physical CatM profile also explicitly disables PSRAM. Its resolved build
uses one ordinary heap region, and its linked heap begins 11,952 bytes later
than this QEMU image. Synthetic framebuffer/flash storage, physical I/O-buffer
and BLE-controller costs differ between the two. This fixture is therefore
not a byte-for-byte physical heap model, and increasing fixture memory would
not establish physical capacity. Enabling PSRAM or changing the retained
export contract would require their own product changes and qualification.

## Fixed feature allocation and remaining gates

The [target workflow](../../.github/workflows/nuttx-qemu.yml) assigns fixed
flash and image budgets to the complete aiding feature. The upload linked-flash
allocation increases by 16 KiB. The coexistence allocations increase by 48 KiB
of linked flash and 64 KiB of image space; the image allowance accounts for
packaging alignment as well as linked content.

| Fixture metric | Allocated limit (B) | Limit (KiB) | Margin over recorded image (B) |
| --- | ---: | ---: | ---: |
| Upload linked flash | 802,816 | 784 | 12,380 |
| Upload image | 835,584 | 816 | 16,848 |
| Upload static RAM | 104,448 | 102 | 2,884 |
| Coexistence linked flash | 786,432 | 768 | 19,640 |
| Coexistence image | 851,968 | 832 | 11,240 |
| Coexistence static RAM | 151,552 | 148 | 2,180 |

The coexistence margins above use the separately instrumented image as the
recorded reference. Both static-RAM ceilings, the logging fixture limits, and
all runtime heap, stack, payload, lifecycle and recovery assertions remain
unchanged. These budgets enable the previously skipped runtime gates to run;
they do not make those gates pass.

The maximum-payload/three-TLS allocation failure above remains a runtime
blocker. Ordinary PPP/BLE/map/aiding execution and offline
cache/qualified-clock execution are being qualified separately. Current results belong on
[PR #529](https://github.com/yongkyuns/nxrs/pull/529), with their exact source
and image identities. Physical receiver timing and board behavior require
separate physical evidence; neither a successful build nor QEMU execution
establishes that qualification.
