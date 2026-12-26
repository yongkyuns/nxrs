# GNSS aiding integration: resources and qualification

The measured production candidate `6604ec8c` added **46,440 bytes of linked flash**
and uses **7,232 fewer bytes of static RAM** than main at `33135690`. The
maximum-size live-payload fixture passes with three TLS contexts after a TLS
memory reduction recovered 16,640 bytes before the body allocation. Its smallest
held observations leave 6,232 bytes free and a 4,456-byte largest free block.
The remaining margin is tight.

The [physical cold-start fixture](ttff/README.md) records the receiver and
TTFF qualification. The measurements below identify the tested revisions and
retain the initial allocation failure and earlier controlled build for review.

## Public live aiding through an iPhone

On December 1, 2026, Nxrs Home on an iPhone 14 Pro forwarded public live
aiding over Bluetooth LE to a CoreS3 K128 with an M135 NEO-M9N. The host relay
used [the GPS freshness change](https://github.com/yongkyuns/nxrs/pull/542).
The CoreS3 ran an instrumented `m5stack-cores3-stamp-catm` build based on
`f339f353` and used the phone for connectivity. The first relay request was
deliberately declined so recording could begin before the startup retry.

The M9 acknowledged all 176 messages, including the UTC hint and the
11,684-byte five-constellation payload. The iPhone recording covered injection
on both IMUs for a 49.36-second sample window. The onboard IMU averaged
101.52 Hz, the module IMU averaged 100.51 Hz, and neither stream had a sequence
gap. This validates delivery during that recording. See the
[separate cold-start comparisons](ttff/README.md) for time-to-fix measurements.

## Current production footprint

[Run 46358746655](https://github.com/yongkyuns/nxrs/actions/runs/46358746655)
built product `6604ec8c0d0d26ebccf62b2f2f416b26752f59de`, tree
`2c89f9915f60d12889b237c53c7e63f45febb520`, using the same production profile,
checkout/output paths, command, compiler and native inputs as the retained pair
below. Native compilation, 135 ABI witnesses and windowed-stack inspection
passed. The job's comparison then failed on an incorrect requirement that the
prepared TLS bridge archive must change. All 15 byte-equal input receipts,
profile semantics, provider/package/feature selection, generated configuration
and provenance checks had passed before that assertion.

`libtls_native.a` contains the platform entropy bridge. The SDK AES code is
compiled separately into the SDK archives by
[`build_sdk.rs`](../../tools/build-support/cargo/build_sdk.rs). Every prepared
native archive is unchanged from the earlier integrated control. Requiring all
of them to remain unchanged is the corrected comparison gate. The retained
binaries and independently recomputed section accounting give:

| Production metric | Main `33135690` (B) | Earlier integration `3ee96460` (B) | Current `6604ec8c` (B) | Current change from main (B) |
| --- | ---: | ---: | ---: | ---: |
| Linked flash | 874,700 | 922,276 | 921,140 | +46,440 |
| Static RAM | 161,140 | 161,332 | 153,908 | -7,232 |
| Unpadded image | 985,312 | 986,152 | 986,152 | +840 |

| Changed allocated section | Main (B) | Earlier integration (B) | Current (B) |
| --- | ---: | ---: | ---: |
| `.flash.text` | 726,580 | 773,124 | 771,988 |
| `.flash.rodata` | 67,808 | 68,648 | 68,648 |
| `.dram0.data` | 20,520 | 20,712 | 20,712 |
| `.dram0.bss` | 77,584 | 77,584 | 70,160 |

Relative to `3ee96460`, the RAM revision removes 1,136 bytes of linked flash and
7,424 bytes of static RAM. The omitted AES tables account for all of the static
reduction: seven 1,024-byte tables and one 256-byte inverse substitution table.
The remaining tables/state occupy 1,324 bytes. The only changed named text sizes
are `mbedtls_aes_crypt_ecb` (-835 bytes) and `aes_gen_tables` (-251 bytes), with
another 50 bytes removed from literals/alignment. Named Rust function sizes are
unchanged. All three images retain the same aligned rodata file offset, so the
840-byte packaged-image delta does not measure the added executable content.

The executed build workflow is `b67a5ade541680e6d5d9a520407177ed57c984ca`; it
explicitly checks out the product source above. Its
[artifact 15350877144](https://github.com/yongkyuns/nxrs/actions/runs/46358746655/artifacts/15350877144)
has verified archive SHA-256
`c8e0739031700c56e84c7c5317fbe2a156a5d859c366eecf3c0b7ffb9d758c44`.
It retains the failed comparison, exact new binaries and both original controls.

| Current production file | SHA-256 |
| --- | --- |
| ELF | `f7371668ce4ef0c7e57379e94447ad0e275c6cdd7f1651c62400118c5ab497c0` |
| Unpadded image | `e4f52c52a1a3e52b283d7bb838aa6ba04d6bc4c5507ff446f21abb9c1e50be24` |
| Map | `a7b3dc2c1a055bc66f12208bc07a9b9307ff4a93e4c456d44d96acafa28c22b0` |

The corrected archive-only comparison
[run 46363959871, job 141665201696](https://github.com/yongkyuns/nxrs/actions/runs/46363959871/job/141665201696)
passed. It verified the exact retained artifact, all three source trees and
ELF/image/map hashes, original failed-run/workflow identity, product TLS inputs
and retained ABI/windowed-stack receipts. It reran all 15 input and semantic
checks, required complete prepared-archive equality, and verified the exact
AES-table inventory and section totals. No firmware or control was rebuilt.
Replay revision `2a4e126304aead2db679b37ae2759900babfe781` retains its complete
procedure and original failed-run evidence in
[artifact 15351478627](https://github.com/yongkyuns/nxrs/actions/runs/46363959871/artifacts/15351478627),
with archive SHA-256
`5e001baf1af7cac84e5b0273730c4086d8afa51bc3ca78926b5eb040008b5e52`.

## Original paired control: source and retained evidence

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

## Original paired control: matched production build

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

## Original paired control: production measurements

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

The table below attributes the original `3ee96460` comparison, before the AES
RAM reduction. It groups distinct ELF `FUNC` ranges contained in allocated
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
The runtime check also failed. Immediately before the response header
advertising a 65,536-byte body was sent, the native snapshot contained:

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

## TLS RAM recovery and maximum-payload result

Product revision `6604ec8c0d0d26ebccf62b2f2f416b26752f59de` reduces each TLS
connection's Rust plaintext retry allocation from 4 KiB to 1 KiB. Callers already
advance by the returned write count and preserve pending data. Native input and
output buffers, read and certificate limits, TLS versions and cipher suites
remain unchanged. The pinned crypto build also omits unused inverse AES
operations and computes rotated forward-table values from one retained table.
The remaining lookup table stays in RAM. AES-GCM still operates in both
directions.

The candidate passed actual host SDK, sanitizer, CSR and OpenSSL controls,
including 16 MiB socket backpressure, changed-write retries, TLS 1.2/1.3,
certificate/pin refusal, exact JPEG delivery, deadlines and lifecycle checks.
Those controls establish interoperability and ownership behavior; the native
measurements below establish this fixture's resource use.

[Run 46357975359, job 141646421564](https://github.com/yongkyuns/nxrs/actions/runs/46357975359/job/141646421564)
built fresh firmware and passed both footprint and runtime gates. Its native
and resolved configurations are byte-identical to the failed integrated image.
The heap/PSRAM settings and runtime assertions are unchanged.

| Before-header measurement | Failed integration (B) | RAM recovery (B) | Change (B) |
| --- | ---: | ---: | ---: |
| Native heap capacity | 288,488 | 295,912 | +7,424 |
| Allocated bytes | 233,264 | 224,048 | -9,216 |
| Free bytes | 55,224 | 71,864 | +16,640 |

The native ELF's AES tables/state decreased from 8,748 to 1,324 bytes. The
7,424-byte static saving and the 9,216-byte reduction across three live retry
buffers account for the measured pre-header improvement.

All five held-body observations established a 65,544-byte native allocation
delta for the 65,536-byte payload. BLE and collector each delivered another
report while the payload was held and the aiding connection remained open.

| Case | Held free bytes | Held largest free block (B) |
| --- | ---: | ---: |
| Live 1 | 6,320 | 6,296 |
| Live 2 | 6,232 | 4,512 |
| Live 3 | 6,232 | 4,456 |
| Interrupted 1 | 6,312 | 6,088 |
| Interrupted 2 | 6,264 | 4,512 |

The smallest held sample had **6,232 free bytes and a 4,456-byte largest block**.
The recorded native lifetime high-water was 290,760 of 295,912 bytes,
corresponding to 5,152 bytes free at that point. This includes startup and other
activity and does not identify an aiding-only peak or a bound on future
workloads. The remaining margin is tight.

Three complete live lifetimes each produced one fresh UTC seed and eight exact,
ordered orbital frames. Raw checksums, byte identity and independently timed
UTC-interval containment passed. Source sample to last orbital frame took
15.08–15.15 seconds. Two interrupted transfers each queued a 32,768-byte body
prefix on the host, made one bounded retry, and injected no aiding. The oversized
response advertised a 65,537-byte body. The host sent no body, and the receiver
injected no aiding. Navigation and telemetry continued, and all six receiver-configuration
histories restored the original state.

Every teardown returned to **37,376 bytes used and 258,536 bytes free**. The cold
baseline was 32,464 used / 263,448 free, so first use retains 4,912 bytes. Checked
warmed cycles show no progressive allocated-byte growth. The largest free block
decreases from 263,104 bytes cold to 114,872 bytes after live/oversize sessions
and 114,864 bytes after interrupted sessions, then remains stable within those
checked scenarios. This is not a zero-retention result.

Across 110 stack observations, GNSS had the smallest touched-stack margin:
904 of 4,376 bytes free, or 20.66%. The 15% failure and 20% warning thresholds
remain unchanged. The run also passed 135 ABI witnesses, windowed-stack
inspection, the architecture gate, 11 experiment controls and 21 aiding-fixture
controls.

The instrumented image measured 765,664 bytes of linked flash, 141,948 bytes of
static RAM and 840,728 bytes of unpadded image. Relative to the failed fixture,
linked flash decreased by 1,128 bytes, static RAM by 7,424 bytes, and image size
did not change. This is separate from the controlled production comparison.

### Retained current memory evidence

The qualification commit is `a5aa26223bc730f3d17194696a2421d56a3da754`, with tree
`6993369d873da73056b3597a6f79a3133070f179`. Its product pin is `6604ec8c` with tree
`2c89f9915f60d12889b237c53c7e63f45febb520`. The source-status receipts are clean;
retained TLS and fixture hashes match those Git sources.

[Artifact 15350275060](https://github.com/yongkyuns/nxrs/actions/runs/46357975359/artifacts/15350275060)
has verified archive SHA-256
`4844cbbe171576756855bfa0579bc3a21fa2cbcddf74c994d89df2bc038de8ce`.

| Retained file | SHA-256 |
| --- | --- |
| ELF | `4d381650e6d0cd3f7b908da89a08ce30e4fe1f904e87d508dd880930fcb48c3c` |
| Map | `2918944b1191b9f2f6d50cfbabead1695cf8137cb6b0c77ef739348fd4772532` |
| Unpadded image | `b8586a0c5cc086520f6a6ce7bfae120995ac65f03b31e79c578c3c18fa13c843` |
| Merged image | `452ae4451850a7622ea6820523ffe5e7376efbe5556402743e1e21c4abd8054a` |

The result qualifies this synthetic maximum-size **live** payload with three
TLS contexts and repeated teardown. It does not qualify a maximum predicted
cache, physical board heap, hardware crypto timing, physical receiver/UART
acceptance, TTFF, energy, clock accuracy or persistence. Physical qualification
must account for the small measured free-space and contiguous-block margins.

## Qualified local clock and offline cache

[Run 46362455958, job 141660452010](https://github.com/yongkyuns/nxrs/actions/runs/46362455958/job/141660452010)
passed the complete offline lifecycle on the verified retained firmware from
product `6604ec8c`. The test uses ordinary GPIO edge timestamps, TIM-TP labels
and matching NAV-PVT fixes. Its native observer only reads clock state; it does
not set realtime or application trust. The three tracker launches establish:

| Launch | Observation |
| --- | --- |
| Populate the cache | One authenticated predicted-artifact request writes the real cache record. PPS is disabled. |
| Cache-only operation | At least eighteen early reports, with ordinary navigation UTC present by the observation, produce no aiding. GPIO PPS and matching valid fixes then qualify the clock and release one fresh seed plus the exact current-day cached orbital frames. No network options, BLE connection or extra provider/modem activity are used. |
| Restart in the same boot | PPS remains disabled and native realtime survives. At least three early reports, with ordinary navigation UTC present by the observation, produce no aiding while the previous reference is still within its original lifetime. All 50 reports complete without a later cached injection. |

Provider query and modem command counts remain at one and nine respectively
through the two offline launches. The positive launch ends with synchronized
quality; the restarted launch ends with unknown quality. Both IMUs continue
and all receiver/PPS configuration changes are restored. The temporary
filesystem survives these tracker restarts; this does not test reboot
persistence.

The restart proof uses a new acknowledged native monotonic read requested after
the early no-aiding observation. The single native writer publishes both words
before its acknowledgement and leaves them unchanged until a new request,
avoiding torn 64-bit reads on the 32-bit target. It does not reuse a FIFO capture
timestamp. The proof conservatively uses the positive phase's **first** PPS
edge, so it does not depend on a later edge having passed clock admission.

| Native observation | Value |
| --- | ---: |
| First qualifying-phase GPIO edge | 45,456,853 us |
| Restart PPS capture enabled | 48,447,162 us |
| Acknowledged no-aiding observation | 50,449,815 us |
| Age from the first edge | 4,992,962 us |
| Margin below the strict five-second gate | 7,038 us |
| Surviving realtime at restart | 1,800,000,043 s |

That 7.038 ms is a narrow **fixture sequencing margin**, not a measured physical
clock error or extra product lifetime. The observer runs on the existing 1 Hz
test watchdog. The product's original five-second expiry is unchanged. The
positive phase uses 26 reports at 500 ms; the restart phase uses 50 reports at
the normal 200 ms interval, preserving the early observation and a roughly
ten-second total negative observation window.

The fresh injected seed is 1,800,000,042,010,000,000 ns with a reported
1,013,372,193 ns uncertainty. That injection envelope includes the driver's
one-second frame-write/serialization bound; it is not the clock owner's
qualification uncertainty bound. Exact selected-frame bytes/order and the fresh time
envelope pass their independent fixture checks.

### Offline source and retained evidence

The replay source is `aa7974a7f578ced0a3e2e17226c19674877ae2dc`, tree
`0170ec492ff782ea006af06898a2fed0156f50e2`. Its firmware was compiled from
`c75951273643014d4e3a7d78a43d03364b6f670a`, tree
`7d8ae0829709760c6521aa51fc9c9d4c7cdc6796`, in
[run 46358279921](https://github.com/yongkyuns/nxrs/actions/runs/46358279921).
Both pin the exact product source `6604ec8c`. Replay source changes are limited
to the host scenario, host controls, guide and workflow; product, profile and
native fixture code remain unchanged.

The replay verifies the compiled archive, source identities and all four
firmware files, validates the retained 135-witness ABI receipt, reruns
windowed-stack inspection and executes the full runtime oracle. The emulator
is rebuilt from the same pinned source; its old and new hashes are retained
separately, without claiming an identical execution environment. Nine host
controls pass.

[Artifact 15350524097](https://github.com/yongkyuns/nxrs/actions/runs/46362455958/artifacts/15350524097)
has archive SHA-256
`b6f952192ae56fc8c6a4a9766ad127c6dfd688d94eb9605876429c29fe4e0bd9`.

| Retained offline file | SHA-256 |
| --- | --- |
| ELF | `9c51eae99a8407fd6e7d2b0f0337d8f86f98832122eff035b5ac9d7d615da3bc` |
| Map | `a9a841c01b142d3c3e61ddcdbd983d69be4f2e36fc07cff1938a36e43bf2d342` |
| Unpadded image | `f6700d75ccfc74f5f8e97b4793e8d18ecf2eec499fb11a77db008435506362df` |
| Merged image | `6fa9f7371967cdfc9ebc1a2fad5778fada32ff97b546f38e5ffaaea43a4aead6` |

The initial native wrapper failed to find `dashboard_init.c` in
[run 46353042485](https://github.com/yongkyuns/nxrs/actions/runs/46353042485);
the supported target include path fixed that compilation failure. The compiled
`c7595127` run then passed the positive cache/no-network phase but its restart
witness arrived at 5,004,961 us, outside the strict gate. The first host replay,
[46360466104](https://github.com/yongkyuns/nxrs/actions/runs/46360466104), ended
the positive phase after 25 reports and timed out before clock qualification
released the cache. The passing replay restores the full positive phase and
changes the restart reporting cadence. Neither failure was waived, and neither
required changing product clock trust or extending its expiry.

## Ordinary target and portable verification

[Portable run 46357881177](https://github.com/yongkyuns/nxrs/actions/runs/46357881177)
passed all six jobs on product `6604ec8c`: Linux, macOS, Windows, architecture
boundaries, no-std Cortex-M0 compilation, and shared mocks in Node/Chromium.

[Ordinary target run 46357881159](https://github.com/yongkyuns/nxrs/actions/runs/46357881159)
passed native linkage/ABI/preemption, BMI270 GPIO/FIFO behavior, one-IMU
logging/rotation/clean exit, the periodic clock contract, firmware footprint,
explicit/silent PPP recovery, and BLE export/map write recovery. Its aiding
matrix passed through `artifact-truncated`, including live delivery and both
predicted-cache lifetimes. The 35-minute overall job budget cancelled the last
`artifact-loss` case. No workload oracle failed before cancellation. This is
an incomplete ordinary run, not an all-green result.

The completed export scenario delivered 6,004/6,004/120 samples at 100/100/2 Hz
without acquisition gaps, with capture-pool high-water 246 of 512 records and a
maximum observed service gap of 11 ms against its 100 ms gate. Dashboard updates
had a 2.27-second maximum gap against a four-second gate. Reconnection and map
delivery also remained gap-free; an interrupted map ingress write recovered
without duplicated TLS bytes. These are passing workload gates, not a paired
measurement of the TLS change's performance cost.

Five ordinary post-session heap observations were identical: 37,384 bytes used,
258,560 free and a 101,824-byte largest block. Their baseline was already after
export, so they do not establish cold-start retention. They are separate from
the instrumented maximum-body fixture's heap values above. Explicit PPP loss
retained 16 live reports; silent loss retained 97, was detected in 19.20 seconds
of guest time within the 14–22 second gate, and recovered TLS after 23.39 seconds
of host time. The intentional stack-guard control correctly triggered a native
assertion after a write inside the protected 256-byte margin; no unexpected
panic or out-of-memory event occurred.

GNSS touched-stack observations in export and predicted aiding
fell below the 20% warning target; the lowest was 832 of 4,384 bytes free
(18.98%), above the unchanged 15% failure threshold. These observations belong
to their ordinary scenarios and do not replace the maximum-body measurements.

The [retained ordinary artifact](https://github.com/yongkyuns/nxrs/actions/runs/46357881159/artifacts/15350642575)
has archive SHA-256
`f5ea52653ccfa864999f59f960d880cccfebc5892c597ffac0bdf419a8026620`.
The complete aiding matrix subsequently passed in
[run 46364474543, job 141666851535](https://github.com/yongkyuns/nxrs/actions/runs/46364474543/job/141666851535),
using its exact verified firmware and the unchanged 120-second per-case
watchdog. All 21 fixture host controls and all 12 runtime cases passed:

| Runtime group | Result |
| --- | --- |
| Valid time | One request and one UART seed, with concurrent telemetry/navigation and restored receiver configuration. |
| Unavailable, wrong pin, truncation, delay, receiver UTC and PPP loss | No invalid seed. Wrong-pin admission reaches no provider query; PPP loss uses the existing two-attempt budget. |
| Live artifact | One fresh time seed and four exact orbital frames, with BLE, collector and navigation progress. |
| Predicted artifact | Initial NXA1 download and later NXT1 time-only refresh each deliver the two exact selected cached orbital frames. |
| Malformed, truncated and interrupted artifacts | No orbital injection; bounded recovery and receiver-configuration restoration pass. |

The successful replay source is `f39355bbfafb77c04caa57197525e1618151f969`,
tree `d87fee670a4d643918f3a5155d3c7bcf8af2844d`. Its source guard permits only
three replay-host files to differ from product `6604ec8c`. The run validates
the original cancelled run, source tree, archive, firmware/configuration hashes
and retained 135-witness ABI receipt, then repeats windowed-stack inspection.
It rebuilds only the pinned host emulator and executes the original runtime
command. No firmware or SDK rebuild occurs.

[Replay artifact 15351973310](https://github.com/yongkyuns/nxrs/actions/runs/46364474543/artifacts/15351973310)
has archive SHA-256
`becb2651735ee96f5e6a1acdfbb9703e175f79c46a4c6ef21c5b2177058fb6f9`.
It retains the original ZIP/log and source receipts alongside the complete new
case logs and runtime exit status. The first replay attempt,
[46364289033](https://github.com/yongkyuns/nxrs/actions/runs/46364289033), stopped
before firmware execution when the GitHub CLI refused ANSI bytes in the raw
job-log download. Explicit raw-output permission for the redirected log/ZIP
downloads fixes that retrieval step without changing receipt or runtime gates.

The ordinary compiled merge is `79caecfe76b19652be7c8de6740814c461a6b223`.
Its tree is exactly the product's `2c89f9915f60d12889b237c53c7e63f45febb520`.

| Retained ordinary coexistence file | SHA-256 |
| --- | --- |
| ELF | `bb32266d142130619ddb16c33eecc85fbcecdf793e0e4b60cc3a21ffcdeda44d` |
| Map | `2af027857466b22f84176a5774d23c5abfbc887a361324e370d89024ef251faa` |
| Merged image | `677c1b76660921d22c590924abea9aa4d553f40746db436d1ed30f0f73ba34e2` |

The ordinary workflow's overall timeout increases to 60 minutes. Observed
setup, builds and earlier runtime stages took 26 minutes 56 seconds; the 12
existing aiding cases each permit 120 seconds, or 24 minutes in total. The
larger job budget accommodates that existing workload, artifact upload and
runner variation. Individual runtime watchdogs and product deadlines are
unchanged.

### ARM timing-capture prompt correction

The broader product CI audit found one separate failure in
[ARM std-demo job 141654201336](https://github.com/yongkyuns/nxrs/actions/runs/46357881221/job/141654201336).
The native timing fixture printed `NXRS_TIMING_WITNESS PASS rounds=4`, completed
its loss-free note dump and returned to NSH. The captured output ended in
`nsh> ` followed by `ESC[K`. The host capture script's literal `endswith(b'nsh>')`
test missed that complete prompt and waited until its 60-second deadline. The
timing fixture, script, native inputs and workflow were unchanged between main
and product `6604ec8c`; this was an existing prompt/chunking bug.

[`qualify_timing_qemu.py`](../../tools/memory-explorer/tests/qualify_timing_qemu.py)
now recognizes only a complete NSH prompt and its known optional erase-line
suffix. Raw console bytes, native evidence parsers, acquisition-bridge checks,
the console-size bound, deadline and process cleanup remain unchanged. All
14 focused host tests pass, including the actual capture loop with virtual
time, coalesced/fragmented prompts, incomplete or unsupported sequences, and
native failure/incomplete-evidence rejection. Loading the unmodified runner
reproduces the timeout on all three ANSI cases while the plain cases pass.

The original
[ARM artifact 15350851622](https://github.com/yongkyuns/nxrs/actions/runs/46357881221/artifacts/15350851622)
has archive SHA-256
`77f6eda20aa0678b27edaddf2cf00d0de9202d91413ae75cd103cdb60ccf8fc3`.
Its complete 12,266-byte console has SHA-256
`f7f374b807f9d325da0a7a2d76e5d11389f14aaecb81882ef9755aedf635bb3a`.
That unchanged capture passes the corrected host loop with mocked process
boundaries and both original evidence parsers: 17 scheduler switches, 33 IRQ
entries/exits, 50 application markers, four acquisition scopes/wakes and two
disabled probes, with complete framing and no lost records. This is retained
capture/host-parser validation, not a new native execution or complete ARM CI
rerun.

## Fixed feature allocation

The [target workflow](../../.github/workflows/nuttx-qemu.yml) assigns fixed
flash and image budgets to the complete aiding feature. The upload linked-flash
allocation increases by 16 KiB. In the upload build at `04fc6e16`, the
`.flash.text` end crosses `0xb0000` by 2,864 B. This moves the aligned
`.flash.rodata` image offset to `0xc0000` and adds one 64 KiB page to the
packaged-image budget. The [CI image](https://github.com/yongkyuns/nxrs/actions/runs/46424334285/job/141867293683)
measured 885,288 B of packaged image, 802,368 B of linked flash, and 94,140 B of
static RAM. The coexistence allocations increase by 48 KiB
of linked flash and 64 KiB of image space; the image allowance accounts for
packaging alignment as well as linked content.

| Fixture metric | Allocated limit (B) | Limit (KiB) | Margin against pre-recovery reference (B) |
| --- | ---: | ---: | ---: |
| Upload linked flash | 802,816 | 784 | 12,380 |
| Upload image | 901,120 | 880 | 82,384 |
| Upload static RAM | 104,448 | 102 | 2,884 |
| Coexistence linked flash | 786,432 | 768 | 19,640 |
| Coexistence image | 851,968 | 832 | 11,240 |
| Coexistence static RAM | 151,552 | 148 | 2,180 |

The coexistence margins above use the separately instrumented pre-recovery
image at product `3ee96460` as the recorded reference. Both static-RAM ceilings,
the logging fixture limits, and
all runtime heap, stack, payload, lifecycle and recovery assertions remain
unchanged. These budgets enable the previously skipped runtime gates to run;
they do not make those gates pass.

## Physical qualification

On CoreS3 with CatM inactive and a Mac BLE peer, 64 KiB could not be
allocated. At 48 KiB the largest available block fell to 5,824 bytes.
At the 40 KiB Motion Tracker limit, the largest available block stayed at
13,664 bytes or more while the body was held. A download interrupted at
32 KiB retried and completed the M9 UART write. Both IMUs delivered about
100 Hz for 59 seconds with zero sequence gaps. GNSS acquisition retained
688 bytes of stack headroom. This run used GPS and Galileo orbit data padded
with discarded time records to exercise the maximum allocation.

Starting the cellular worker on the same CoreS3 without an active modem
reduced the largest free block to 37,528–37,568 bytes before allocation.
Both 40 KiB attempts returned out of memory before reaching the GNSS UART.
At 24 KiB, with the worker still offline, a transfer interrupted at 16 KiB
retried and completed the M9 UART write. The largest free block measured at
least 12,208 bytes while the body was held, and both IMUs delivered about
100 Hz for 54 seconds with zero sequence gaps. The GNSS stack minimum was
688 bytes free.

In QEMU a 24 KiB retry after a 16 KiB interruption completed with BLE and
collector TLS active, delivering eight exact orbital frames. Physical collector
TLS still requires an active CatM link for qualification.

Use the intended CoreS3 CatM profile and record the board, receiver firmware,
resolved configuration, source tree and flashed image hash with each result.
The profile's PSRAM setting and actual BLE/controller allocations are part of
that configuration. The emulator's heap values cannot establish the physical
board's remaining capacity.

| Physical question | Required observation |
| --- | --- |
| Does the maximum workload fit? | Qualify the cellular budget on CoreS3 with BLE and collector TLS active. Measure heap and task stack headroom through injection and repeated joined teardown. Include sustained sensor acquisition and export progress. |
| Does the receiver accept the assistance? | Actual UART traffic, receiver responses and continued navigation for fresh live assistance, the current predicted epoch, malformed/truncated input and interrupted transfer. Software transport completion remains `Unconfirmed`. |
| Is local clock admission valid? | Valid UTC without qualifying PPS must not inject cached bytes; qualified PPS/fix must release the expected epoch; stop/restart must revoke that trust even if native realtime survives. Measure physical uncertainty separately. |
| Does the cache survive its intended storage lifecycle? | Real filesystem write/rename, failed or interrupted writes, integrity rejection and reboot recovery. A persisted cache alone must not establish trusted time. |
| Does aiding improve acquisition? | Matched unaided/aided trials with controlled receiver starting state, antenna and sky conditions, reporting the trial distribution and timeouts. Separate live and predicted cases; record energy and time to first fix. |
| Does the TLS memory change preserve product throughput? | Physical BLE/collector traffic and any shared camera workload at the same configuration, including backpressure and reconnects. Host interoperability and QEMU progress do not establish hardware crypto cost. |

The physical run should retain the measured GNSS stack warnings and the tight
maximum-body heap margin as explicit review items. No physical receiver
acceptance, TTFF, energy, clock-accuracy, persistence or throughput result is
claimed here.
