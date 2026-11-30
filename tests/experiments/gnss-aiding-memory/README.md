# Integrated maximum GNSS artifact memory qualification

This experiment checks the 65,536-byte artifact admission bound in the existing
Motion Tracker application while BLE, collector and aiding TLS are active. It
measures the current-main aiding integration in its own qualification branch,
`codex/gnss-aiding-integrated-memory`.

The production source is pinned by `memory_base` in [run.sh](run.sh). The runner
records that commit and tree, and rejects changes outside the experiment, its
workflow and the existing simulator fixtures. It uses
`esp32s3-qemu-tracker-coexist`, the existing `probe` feature, trace-only
backtrace and immediate panic abort. Product source and profile settings are
unchanged; this instrumented fixture is separate from production footprint
measurements.

## Workload and observations

The exact-size live body contains 2,029 validated 32-byte initial-time frames
and eight 76-byte ephemerides with distinct satellite identifiers:
`2,029 × 32 + 8 × 76 = 65,536`. The receiver driver skips the stored time frames
and creates one fresh UTC seed. This deliberately synthetic body stresses
admission, storage and validation at the bound. It is not provider data or
evidence of correct satellite orbits.

The existing aiding fixture remains responsible for authenticated requests,
time uncertainty, exact UART bytes/order, no partial artifact injection,
bounded retries, continuing telemetry and receiver configuration restoration.
The experiment adds three live tracker sessions in one boot, two interrupted
maximum-size responses in another boot, and a header declaring 65,537 bytes.
Successful live sessions have one warm cycle followed by two checked recovery
cycles; interrupted sessions have one warm and one checked recovery cycle.

Maximum live sessions span 95 seconds: ten seconds of startup, the existing
45-second acquisition plus 30-second receiver transaction budgets, and ten
seconds for the continuing-telemetry/navigation checks. The 191 reports at
500 ms spacing include both endpoints of that interval. The host UART observation
allows 75 seconds after the source finishes queuing its response; host `sendall`
completion does not establish target receipt. Product deadlines are unchanged.

The outer boot default is derived separately: 20 seconds for the initial shell
and baseline heap read, then three sessions of 95 seconds plus 65 seconds of
existing lifecycle waits per session, for 500 seconds total. Those waits cover
monitor startup/prompts, tracker exit/prompts, monitor join, observed TLS closure,
and heap sampling. This outer watchdog does not replace any shorter phase gate.

The maximum-artifact seed accuracy ceiling rounds outward to 48 seconds from
the 45-second exchange, two-second post-receipt allowance, 11 ms source error,
1,000 ppm drift, and three outward millisecond rounding steps. Independent
source-interval containment and the nominal seed-center offset below two seconds
remain unchanged; the 30-second orbital transaction does not relax that seed
freshness check. The ordinary small fixture retains its ten-second completion
wait and 15-second accuracy ceiling. Host regression tests use virtual time to
check both completion deadlines and reject understated uncertainty, a wrong
epoch, or an excessive nominal seed offset.

Before the response header is sent, the host requests a native heap snapshot.
It then sends a bounded first chunk and holds the rest until the target shows
the payload allocation. Both BLE and collector must continue delivering with
the aiding connection still open. The source then finishes the valid reply or
executes the existing PPP-loss case. Each TLS write is at most 1,024 bytes.

The native probe lives only in `tests/nuttx-std/tracker-sim/devices.c`. A request
is serviced by the existing touch task. It publishes seven fixed-width heap
values before acknowledging the request. No observer thread is added. The
snapshot storage is 36 bytes in this fixture; it is absent from product builds.

Current allocated bytes, free bytes and largest free block describe a sampled
state. Native `maxused` is the lifetime high-water value, including startup.
`mallinfo` takes the allocator lock and drains deferred frees, so these are
instrumented observations. They do not establish a whole-lifecycle peak or
physical latency bound. The existing touched-stack parser retains its 15%
minimum and 20% warning threshold.

After each tracker session has joined and its TLS connections have closed, the
experiment stops the stack monitor and reads `/proc/meminfo`. Warmed live and
interrupted cycles use the existing heap recovery oracle. Native TCP state is retained
between those sessions. The oversized-header case establishes target rejection
and no UART injection; transient allocation ordering remains source/host
evidence because the native snapshots are not an allocation trace.

## Reproduction and evidence

The branch-scoped
[workflow](../../../.github/workflows/gnss-aiding-integrated-memory.yml) runs
`bash tests/experiments/gnss-aiding-memory/run.sh` in GitHub Actions. The runner
builds a fresh tracker image with the existing fixture sources. It runs the
ABI/stack/image gates and host fixtures, and invokes
[qualify.py](qualify.py). Firmware and emulator execution stay in that remote
qualification environment.

The first integrated image, compiled from
`520e1bfe80fea7c3734b53fe3429cc13585da815` with product pin
`3ee96460d8b237876dca68a53f268a1ed707e936`, passed compilation, ABI and windowed-stack
checks in [run 46352506494](https://github.com/yongkyuns/nxrs/actions/runs/46352506494).
It failed the preserved fixture size gates before runtime began:

| Metric | Measured | Unchanged limit | Result |
| --- | ---: | ---: | --- |
| Linked flash | 766,792 B | 737,280 B | Fail |
| Packaged image | 840,728 B | 786,432 B | Fail |
| Static RAM | 149,372 B | 151,552 B | Pass |

An exact-image replay in
[run 46354471653](https://github.com/yongkyuns/nxrs/actions/runs/46354471653)
verified the retained ELF/map/merged-image hashes, compiled source and product
pin, and failed footprint receipt before executing the runtime observer. Both
the footprint and runtime checks failed. Before the body header, native heap
contained 55,224 free bytes and a 55,200-byte largest block. The 65,536-byte body
reservation failed on both bounded attempts; no full allocation or injection
occurred. The replay procedure and exact hashes remain in
[`b7e6b60f`](https://github.com/yongkyuns/nxrs/blob/b7e6b60f7092d60fd5a88d0d625a0de47aafdf31/tests/experiments/gnss-aiding-memory/run.sh).

Fresh builds now use the integrated feature's fixed allocation of 786,432
linked-flash bytes, 851,968 image bytes and 151,552 static-RAM bytes, documented
in the product's
[integration results](../../gnss-aiding-integration/RESULTS.md). This preserves
the original failures as evidence and permits the current runtime gates to
execute. It does not change the heap, payload, transport, stack or recovery
assertions. Fresh artifacts also retain the unpadded binary and hashes of the
product's TLS source/configuration inputs.

The runner collects the unchanged runtime oracles even when size limits fail.
It records `footprint-exit-status.txt`, `runtime-exit-status.txt` and
`qualification-status.txt`, and exits unsuccessfully if either size or runtime
fails. A successful runtime report cannot override a failed size check or
explain a size difference; the matched main/product footprint comparison is
separate.

The previous product's qualification remains on
[`codex/gnss-aiding-memory-qualification`](https://github.com/yongkyuns/nxrs/tree/codex/gnss-aiding-memory-qualification/tests/experiments/gnss-aiding-memory).
Its production pin was `e54f1fc6abc2959056d0f47c40fc16470fc2688a`; its image and
measurements do not qualify the current-main integration. This workflow has a
separate concurrency group and retains
`gnss-aiding-integrated-maximum-payload-memory` from
`target/gnss-aiding-integrated-memory-evidence/`.

The workflow retains source and input identities, the complete fixture diff,
build receipts, matching ELF/map/image, host tests, raw console output and
`memory.json`. That JSON records each phase and preserves partial observations
when a case fails. Instrumented fixture footprint and production linked flash
remain separate measurements; this workload does not establish production
footprint by subtracting the probe's static storage.

This experiment does not cover a maximum-size predicted cache, physical
receiver acceptance, UART timing, TTFF, clock accuracy, energy, or power-loss
persistence. The cache uses tmpfs in the existing simulator, which would add
RAM storage beyond the download buffer and differs from a product flash cache.
