# Maximum GNSS artifact memory qualification

This experiment checks the 65,536-byte artifact admission bound in the existing
Motion Tracker application while BLE, collector and aiding TLS are active. It
extends the small-artifact qualification of [draft PR #523](https://github.com/yongkyuns/nxrs/pull/523).

The production source is pinned to
`e54f1fc6abc2959056d0f47c40fc16470fc2688a`. The runner rejects changes outside
the experiment, its workflow and the existing simulator fixtures. It uses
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

Maximum live sessions run for 90 seconds. Their UART observation allows the
existing 45-second acquisition plus 30-second receiver transaction budgets.
The full three-session boot is bounded at 320 seconds. The maximum-artifact
seed accuracy ceiling is 48 seconds, preserving the small fixture's three-second
margin above its exchange budget. Independent source-interval containment and
the nominal seed-center offset below two seconds remain unchanged; a larger
ceiling does not claim greater UTC precision.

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

The branch-scoped [workflow](../../../.github/workflows/gnss-aiding-memory.yml)
runs [run.sh](run.sh) in GitHub Actions. It installs the pinned tools, builds the
ordinary tracker with its existing fixture sources or verifies a retained image,
runs the appropriate gates and host fixtures, and invokes [qualify.py](qualify.py).
Firmware and emulator execution stay in that remote qualification environment.

The first image was built from `d452d521a30fe231a0e1cb575bc7ac0e4aec89d7` in
[workflow 46347669019](https://github.com/yongkyuns/nxrs/actions/runs/46347669019).
It passed ABI, stack-code and footprint gates, but its target run ended at the
inherited ten-second UART observation window. Host `sendall` had queued the
large response while the target was still receiving it. The replay uses exactly
that ELF/map/merged image, with pinned SHA-256 checks and a source comparison
that permits only host-fixture/workflow changes. The original unpadded-image
footprint receipt is reused after image verification because the archive did
not retain the separate unpadded binary. This is not a new production build.

The workflow retains source and input identities, the complete fixture diff,
build receipts, matching ELF/map/image, host tests, raw console output and
`memory.json`. That JSON records each phase and preserves partial observations
when a case fails. Production linked flash remains the separate
[cleanup measurement](https://github.com/yongkyuns/nxrs/blob/bae0b3d1a8077bfeb07ddd4eac369b426b3a75d3/tests/experiments/gnss-cleanup/README.md).

This experiment does not cover a maximum-size predicted cache, physical
receiver acceptance, UART timing, TTFF, clock accuracy, energy, or power-loss
persistence. The cache uses tmpfs in the existing simulator, which would add
RAM storage beyond the download buffer and differs from a product flash cache.
