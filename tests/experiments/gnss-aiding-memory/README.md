# Maximum GNSS artifact memory qualification

This experiment checks the 65,536-byte artifact admission bound in the existing
Motion Tracker application while BLE dashboard, collector and aiding TLS are
active. It extends the small-artifact qualification of
[draft PR #523](https://github.com/yongkyuns/nxrs/pull/523).

The production source is pinned to
`e54f1fc6abc2959056d0f47c40fc16470fc2688a`. The runner rejects changes outside
the experiment, its workflow and the existing simulator fixtures. It uses
`esp32s3-qemu-tracker-coexist`, the existing `probe` feature, trace-only
backtrace and immediate panic abort. Product source and profile settings are
unchanged; this instrumented fixture is separate from production footprint
measurements.

## Result

[Replay 46349851089](https://github.com/yongkyuns/nxrs/actions/runs/46349851089)
passed at host-fixture commit `d56e14f3a87d8812a1e9380e95aeef4591e164ff`, using
the exact firmware built by the first attempt. All six tracker sessions passed:

| Case | Sessions | Target result |
| --- | ---: | --- |
| 65,536-byte live body | 3 in one boot | One fresh UTC seed followed by eight exact orbital frames per session; one query; receiver configuration restored |
| Interrupted maximum response | 2 in another boot | No UTC seed or orbital injection; one bounded unavailable retry; BLE and collector recovered; configuration restored |
| Header advertising 65,537 bytes | 1 in another boot | Rejected with no body sent and no UART aiding injection; configuration restored |

Each held-body observation required a new BLE dashboard report and collector
report while the aiding TLS connection remained open. The five native allocation
deltas were all **65,544 bytes**, with one additional allocated block. This is
consistent with one 65,536-byte body plus native allocation overhead; the probe
does not trace each allocation's owner.

The replay's ordinary heap total was 289,512 bytes throughout:

| Replay phase | Current used | Total free | Largest free block |
| --- | ---: | ---: | ---: |
| First live/loss session, before header | 211,056 B | 78,456 B | 78,416 B |
| First live/loss session, maximum body held | 276,600 B | 12,912 B | 12,872 B |
| Later live/loss sessions, before header | 210,112 B | 79,400 B | 77,664 B |
| Later live/loss sessions, maximum body held | 275,656 B | 13,856 B | 12,120 B |
| After teardown, all six sessions | 37,432 B | 252,080 B | 130,592 B |

The native lifetime `maxused` reached 277,680 bytes in the live and loss boots.
It includes all activity since boot and is not an isolated aiding peak.
All checked tracker-task touched stacks remained above the existing 20% warning
target and 15% floor. The smallest tracker-task proportional margin was
cellular's 3,464 / 15,128 bytes, **22.90%**. The instrumentation's `Stack_Monitor`
itself retained 384 / 1,792 bytes (21.43%) in the raw monitor output. These are
instrumented QEMU observations.

The two checked live cycles and one checked interruption cycle returned exactly
to their respective warm-session `used`, `free`, and largest-block values.
No growing ordinary-heap retention or largest-block regression was observed in
those post-warm cycles. This does not mean a return to the pristine heap: first
use retained **4,968 bytes** (`32,464 → 37,432` used), and the largest block changed
from 256,704 to 130,592 bytes. BLE registration retains two 2,048-byte buffers,
but this experiment does not attribute the complete first-use delta or resulting
allocator layout to individual owners.

The final orbital frame arrived **15.131–15.178 seconds** after the source time
sample and **14.092–14.129 seconds** after the host completed its last TLS write.
This explains why the inherited ten-second observation window failed despite
the unchanged firmware completing within its existing acquisition budget.
Host write completion is not evidence that the target had received those bytes.
The original independent time-interval containment and nominal timestamp checks
passed with the maximum-artifact accuracy ceiling described below. The seeds'
declared uncertainty was 16.794–17.083 seconds, also above the small-response
fixture's original 15-second ceiling. This is reported uncertainty, not a
measurement of physical clock accuracy.

The replay also passed ten experiment host tests, all 21 existing aiding host
tests, the 89-package architecture audit, and the linked windowed-stack guard.
The original build passed its 135-witness ABI check, with the already-known
unsupported raw `SIG_IGN`, and the fixture footprint gates: 677,900 linked flash
bytes, 709,792 unpadded image bytes and 148,348 static RAM bytes. These fixture
sizes do not replace the separate production release measurements.

The retained [replay observations](results/replay.json),
[runner output](results/replay-runner.log), [first partial attempt](results/first-attempt.json),
and [source/artifact manifest](results/evidence.json) record the result. The full
workflow artifact also contains raw console logs, build receipts, ELF, map and
executed image. **The remaining held-body headroom cannot admit the full-rate
export queue; see the scope analysis below.**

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
interrupted cycles use the existing heap recovery oracle. Native TCP state is
retained between those sessions. The oversized-header case establishes target rejection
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

All three replay boots retain the first attempt's ROM warning, `SHA-256
comparison failed`, followed by `Attempting to boot anyway`; its calculated
and expected digest text is identical between attempts. NuttX then starts,
all six tracker sessions exit successfully, and no guest panic or assertion is
reported. This experiment does not diagnose that existing boot warning. The
independent ELF/map/merged-image SHA-256 comparisons establish exact firmware
reuse; they do not validate the ROM's separate integrity check.

The workflow retains source and input identities, the complete fixture diff,
build receipts, matching ELF/map/image, host tests, raw console output and
`memory.json`. That JSON records each phase and preserves partial observations
when a case fails. Production linked flash remains the separate
[cleanup measurement](https://github.com/yongkyuns/nxrs/blob/bae0b3d1a8077bfeb07ddd4eac369b426b3a75d3/tests/experiments/gnss-cleanup/README.md).

This experiment does not cover a maximum-size predicted cache, physical
receiver acceptance, UART timing, TTFF, clock accuracy, energy, or power-loss
persistence. The cache uses tmpfs in the existing simulator, which would add
RAM storage beyond the download buffer and differs from flash-backed storage.

## Full-rate export is outside this workload

The BLE peer uses the existing dashboard connection; it does not request
full-rate capture. The application has no admission rule that excludes capture
while aiding is downloading. An authenticated export request calls
[`Capture::enable`](https://github.com/yongkyuns/nxrs/blob/e54f1fc6abc2959056d0f47c40fc16470fc2688a/app/motion-tracker/src/communications/export.rs),
which reserves 512 scalar sample records before admitting samples. The scalar
fields alone require more than 18 KiB. That allocation cannot fit in the
12,896 bytes free (11,920-byte largest block) observed with the maximum body
held in the first run, or the replay's 12,912–13,856 bytes free and
12,120–12,872-byte largest blocks.

This has a concrete, source-defined consequence. If the export request arrives
at that heap state, the fallible reservation returns `OutOfMemory` and the
[`radio` owner](https://github.com/yongkyuns/nxrs/blob/e54f1fc6abc2959056d0f47c40fc16470fc2688a/app/motion-tracker/src/communications/radio.rs)
ends that BLE session. The tracker, collector and aiding owners remain alive.
In the reverse order, if an admitted capture leaves insufficient room for the
maximum body, the
[`artifact` reservation](https://github.com/yongkyuns/nxrs/blob/e54f1fc6abc2959056d0f47c40fc16470fc2688a/service/navigation/src/aiding/artifact.rs)
returns `OutOfMemory`; the existing aiding policy retries within its metered
attempt limit. These allocation-order outcomes are source analysis, not
additional target workloads executed here.

The separate coexistence fixture's 20 KiB largest-block floor is checked after
tracker teardown. It is not a protected reserve during an active download.
Dashboard and collector progress with a held body therefore does not qualify
simultaneous full-rate export admission.
