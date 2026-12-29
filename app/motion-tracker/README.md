# Motion tracker

## Device composition

Motion Tracker requires a primary IMU and GNSS. Profiles select the devices
and HAL providers. The same entry point runs without a display, touch input
or a secondary IMU when those capabilities are unavailable. The desktop
smoke test exercises the tracker with mock sensors and no display.

```sh
python3 tests/native/motion_tracker.py
```

[One-IMU NuttX acquisition fixture](../../tests/nuttx-std/tracker-sim/README.md#headless-one-imu-tracker)

The runtime composes acquisition, navigation, telemetry and the product
dashboard. The application selects devices, BLE UUIDs, source rates, report
intervals and permitted routes. Its [communications module](src/communications.rs)
owns the worker, collector reconnects, shared TLS identity and
phone/IP map routing. Its `screen` module owns the pages, layout, colors, pairing
actions and redraw deadlines.

| Reusable component | Responsibility | Execution |
| --- | --- | --- |
| [Navigation](../../service/navigation/README.md) | Independent IMU/GNSS observations, one estimator per configured IMU, selected position, bounded capture and optional navigation export | One fusion worker; synchronous export on the communications worker |
| [Connectivity](../../service/connectivity/README.md) | Selected IP session, link recovery and authenticated BLE pairing | Existing HAL workers and communications worker |
| [Telemetry](../../service/telemetry/README.md) | Bounded publication, report cadence and collector delivery | Synchronous calls on the application's communications worker |
| [Maps](../../shared/map/README.md) | Tile protocol, Mercator projection, viewport selection and bounded cache | Synchronous calls by the communications and presentation owners |
| [UI](../../service/ui/README.md) | Reusable strip buffer, native-pixel text, gesture recognition, bounded history and chart damage | Synchronous calls on the application's event loop |
| [Fixed text](../../shared/text/src/lib.rs) | Inline formatting for wire frames and display labels | No allocation or worker |

These components have no dependency on Motion Tracker. Navigation's `telemetry`
feature supplies wire encoders and capture; `ble` adds the paired protocol.
Generic telemetry provides `collector::Reports` and optional `collector-tls`. A one-IMU consumer can
adapt its observation reader to the fixed two-slot wire format without creating
a second source. Arbitrary sensor counts require a deliberate protocol extension.

## Connectivity

Choose the permitted IP bearers when starting the tracker. With no managed link requested,
collector and relay endpoints use ordinary OS IP sockets, so Ethernet or an
already configured Wi-Fi connection works without opening a radio session.

- `--wifi-ssid NAME --wifi-password-file PATH` joins a WPA2 Personal network.
  An intentionally open network requires `--wifi-ssid NAME --wifi-open`.
  Missing or empty protected credentials are rejected. The runtime retains one
  shared passphrase value for joined communications worker restarts. The file
  is provisioned externally and needs its own access protection.
- `--cellular-apn APN` selects a managed PPP link.
- `--collector IPv4:PORT --collector-pin SHA256` enables pinned TLS summaries
  on the selected IP route. `--collector-report-secs` controls that cadence.
- `--ble` starts independent authenticated sensor export on a supported
  BLE peripheral. Pairing is available from the display, too.

A managed Wi-Fi or cellular session needs the corresponding HAL binding in
the product profile. With both configured, supply both network arguments
to prefer Wi-Fi for summaries and GNSS assistance, and allow cellular
when Wi-Fi loses admission. Maps may use Wi-Fi, explicitly selected system
networking or the authenticated phone. Bulk maps never fall back to managed
cellular. The actual cost of Wi-Fi and system networking is unknown, so
configure those routes only when their cost is acceptable. BLE remains
independent of IP recovery. Simultaneous physical radio qualification is
tracked in #425 and #657.

## Vehicle navigation

Motion Tracker starts navigation together with sensor acquisition. In the device's
NuttX shell, run:

```text
motion_tracker
```

The selected profile determines the estimator count. The primary IMU has one
estimator; a configured secondary IMU adds a second independent estimator on the
same computation worker. A worker startup failure stops tracker startup.

The existing `m5stack-cores3-dual-imu` profile supplies the onboard BMI270 and
the M135 BMI270, with GNSS PPS on GPIO10. Follow the existing
[CoreS3 PPS wiring instructions](../../docs/m5stack-cores3.md) so receiver fixes
have capture epochs. This profile starts both estimators.

Each estimator keeps its own bias, mounting, alignment and covariance state.
Every receiver fix is offered to each estimator; two outputs are correlated
because they share GNSS. The navigation service selects one fresh, usable,
aligned output and retains that selection while it remains eligible. It does
not average the two solutions. Losing one IMU invalidates that estimator without
transferring its calibration to the other.

The app connects independent IMU and GNSS acquisition callbacks to the bounded
fusion inbox during setup. Raw readings and capture continue independently of
fusion admission. Both estimators execute sequentially on **one** worker, apart
from display SPI transfers and communications. Inbox loss invalidates the
affected estimator's continuity. Shutdown first stops and joins acquisition,
then drains and joins fusion.

Each estimator holds five IMU samples (about 50 ms at 100 Hz) and orders
pending GNSS fixes against their capture timestamps. Equal timestamps are
predicted through the IMU interval and corrected at its endpoint. Fixes arriving
after that interval is released are counted as `GnssTooLate`. The bounded GNSS
queue holds up to three fixes; overflow rejects the incoming fix. This firmware
holdback is separate from the estimated clock offset, which starts at zero
with 100 ms standard deviation. The device's packet lateness must fit the
holdback for each fix to be used.

On the physical CoreS3, 93 capture-timed GNSS fixes reached the firmware input
57.1–72.5 ms after acquisition (64.3 ms mean). Both lanes rejected all 93 as
late with three retained IMU samples. The numerical worker inbox delay stayed
below 3 ms. This run could not initialize navigation. With eight retained
samples, a 48-second stationary test observed 94 capture-timed fixes, zero
late-fix rejections and zero continuity resets. Both estimators reached tilt
alignment. Four startup fixes per estimator lacked capture timestamps. These
tests used the former 38,400-baud receiver link.

With the eight-sample FIFO at the 921,600-baud default, two 48-second CoreS3
runs (one with BLE enabled) observed 185 capture-timed fixes and zero late
rejections, invalid GNSS frames, missed capture epochs or continuity resets.
Capture-to-submit latency was 24.2–39.6 ms with a mean of 30.9 ms, motivating
the reduction to five retained samples. Two subsequent 90-second runs with
five samples (one with BLE enabled) observed 355 capture-timed fixes and
zero late rejections or continuity resets on either estimator. Mean delivery
age was 31.4 ms, maximum 39.7 ms, and the largest lag relative to the latest
IMU timestamp was 35.4 ms. Both estimators achieved tilt alignment while the
device was stationary.

With the library pinned at `7364032`, the five-sample dual-IMU CoreS3 hardware
qualification build used 1,391,557 bytes of linked flash (+8,460), a 1,431,304-byte image (+88),
and 181,148 bytes of static RAM (unchanged). The host allocation regression
measured 528 additional bytes of fixed storage per estimator and zero allocator
calls over its tested lifecycle. Runtime target peak stack still requires
device measurements.

SIL qualification uses the existing single-core `esp32s3-qemu-tracker-coexist`
profile with 8 MiB of emulated PSRAM and a 240-second recorded replay through a
GNSS outage. Both initialized estimators completed with zero continuity resets
and dropped inputs. BLE delivered 22,852 and 22,851 samples for the two IMUs
at about 99.5 Hz and 343 GNSS fixes at 2 Hz when available, including three
PPP/TLS reconnects. The capture queue peaked at 55 of 969 samples. Joined SRAM
and PSRAM heap use, free-block counts and largest free blocks were identical
after warmup and after replay. Fusion had 21,248 of 61,216 stack bytes free at its peak. The IMU
and GNSS acquisition workers retained at least 34.1% and 60.0% respectively.
All product workers retained at least 20% stack headroom. The diagnostic
`Stack_Monitor` reached 312 of 1,784 bytes free (17.5%), above the 256-byte guard. This verifies
software behavior on the emulator; physical timing and multicore performance
need their own target qualification.

The matched synthetic coexistence build uses 879,659 bytes of linked flash
(3,880 fewer than the previous sensor composition) and 143,244 bytes of static
RAM (unchanged). Full-rate BLE delivered both 100 Hz IMUs and 2 Hz GNSS without
sequence gaps during three PPP/TLS reconnects. Three checked restart, reconnect
and failure cycles recovered identical joined heap usage (17,240 bytes SRAM,
13,464 bytes PSRAM), the same free-block counts and largest free blocks. Peak
heap usage was 25,872 bytes SRAM and 293,576 bytes PSRAM. The 256-byte
stack guard also detected its deliberate overwrite.

The filter requires IMU capture epochs and captured 3D GNSS fixes with altitude,
NED velocity and positive accuracy estimates. Missing timing or measurements are
reported as unavailable inputs. Receiver reception time is not relabelled as a
capture epoch, and missing altitude or vertical velocity is not replaced by zero.
Initial gravity, subsequent vehicle motion and GNSS drive the estimator's own
alignment. A nominal position during alignment is not a selected navigation
output; tilt and yaw readiness are both required.

At the normal report opportunity, at most once per second, the existing system
log reports each configured estimator's state, alignment readiness and input
problems, plus the selected solution's timestamp, WGS84 latitude/longitude,
ellipsoid altitude and north/east/down velocity. These records use the existing
RAM log and relay path.
The navigation service also exposes the same output as a typed `FusionSnapshot`.
Existing USB/BLE capture formats and the dashboard continue showing raw sensors
and receiver fixes; they do not label those measurements as fused navigation.

Motion Tracker reserves 24 KiB for its firmware entry task. The navigation
service owns its 60 KiB release worker stack and 2 MiB debug reservation.
The IMU and GNSS HALs also own their acquisition stack reservations (3,584 and
6,144 bytes respectively on 32-bit targets).
The worker shares one stack between the configured estimators. The app reserves
64 input events for one IMU or 128 for two IMUs, giving about 630 ms of input
coverage at the dual 100 Hz rates and 2 Hz GNSS. Both configurations publish
complete latest estimates at roughly 10 Hz in aggregate. Readers can skip
intermediate estimates; freshness still expires stale navigation outputs.

The workspace release profile optimizes `sensor_fusion`, its numerical
support and the navigation service for execution speed.
The fixed covariance workload must keep up with both sensor streams while the
other capabilities are active. A diagnostic build reports aggregate IMU,
GNSS, reset and publication times, and capture-to-processing age, through
`navigation::fusion` at worker shutdown. Inbox overflow reports the affected
lane and number of dropped offers; the existing terminal reset behavior still
invalidates continuity. No additional thread, inbox or numerical history is
needed for these diagnostics, and production builds omit the timing probe.

For the qualified two-core CoreS3 replay with BLE and Wi-Fi active, the product
profile reserves a 32 KiB instruction cache and 64 KiB data cache. The prior
smaller cache configuration saturated the fusion inbox even after increasing
its capacity. With the larger caches, a full 390-second recorded drive retained
all 78,139 fusion inputs, including the GNSS outage and recovery; the connected
iPhone recorded six minutes without missed samples across all three WPA2
reconnects. The measured cost was 16 KiB of internal heap capacity, and the
fusion stack peaked at 43,488 of 61,208 bytes. These measurements use simulated
sensor acquisition on the physical board and retain the normal radio and
presentation execution paths.

In the no-PSRAM CoreS3 playback test, stack usage at the active sample was
16,928 bytes for the app and 48,848 bytes for the navigation worker. These
measurements cover the recorded sensor workload; communications and later GNSS
outages can exercise other paths. Per-IMU noise and mounting configuration are
supplied through `FusionConfig` in Rust.

### Recorded sensor playback

To run the covered-parking recording through the tracker on CoreS3, prepare the
dataset and add its generated build overlay. The ordinary `motion_tracker`
command then starts playback with the same navigation, display and communications
owners. The full recording is embedded in flash and retains its GNSS outages.
See [recorded IMU/GNSS playback](../../tools/sensor-playback.md) for the preparation
command, one-overlay build, timing contract and qualification scope.

The profile still determines the estimator count. With two configured IMUs,
both lanes replay the recording's single IMU stream to exercise the two-filter
workload; they do not represent independent physical sensors.

## Communications

Motion Tracker's communications worker owns one lazily initialized TLS identity,
one logical wait point and a 21 KiB stack reservation. It advances collector,
map and GNSS relay TCP connection attempts in nonblocking steps. Link loss
retires pending cellular sockets, and viewport changes retire pending map
requests. The cellular HAL owns PPP redial. CoreS3 profiles reserve eight TCP
write-buffer chain heads, disallow dynamic chain-head allocation and limit
each socket send buffer to 4 KiB. Buffered writes are required for the
shared BLE and TCP worker because the native unbuffered send waits for ACKs.

The CoreS3 BLE test left 5,000 usable stack bytes at the highest observed mark
while retaining three map tiles, rejecting a full 40 KiB aiding body, and
reconnecting with gap-free IMU export. Cat-M, TLS, and BLE coexistence was
tested in ESP32-S3 QEMU.

Failed communications spawn returns the exclusive telemetry endpoints to the
caller. Worker exit or unwind closes capture admission; after joining,
`take_telemetry` returns the endpoints for explicit reuse. Pairing commands are
then harmless, map exchange returns `None`, and the retained BLE view reports
`Unavailable`. Full product shutdown joins acquisition before retiring these
endpoints.

On first TLS use, the communications worker reserves one pair of SDK record
buffers and one set of SDK setup objects for each configured role. BLE,
collector uploads, and the shared map and GNSS relay can each use one connection.
On ESP32-S3 the reservation requests 9,440 bytes per role, before allocator
overhead. The TLS identity also provides one scratch workspace for record
processing and BLE pairing. Allocation failure is reported by the communications
owner. See [TLS memory budgets](../../shared/tls/README.md).

## Runtime failure handling

The app retains watchdog arm, feed and disarm failures as the HAL's typed
`DeviceError`, with the failed operation attached. Sensor and touch lifecycle
failures also retain their typed causes. Existing I/O errors are moved intact,
including native error codes and custom source chains. These runtime wrappers
do not allocate strings or box another error. Diagnostic text is rendered only
when a caller writes the error; an arbitrary wrapped I/O formatter can still
perform its own allocation or other work.

The watchdog policy is unchanged: an unsupported watchdog permits operation;
another arm failure prevents startup. The arm attempt now precedes reset-cause
reporting; a real arm failure skips both those diagnostics and the workload.
Normal progress feeds the timer, and
cleanup attempts one final feed before requesting and joining workers. The
original work failure has priority over cleanup failures. After otherwise
successful work, the first cleanup failure is returned with its cause. Other
failed cleanup operations keep their existing operation-only diagnostics; the
app does not accumulate an error list. A nonquiescent shutdown leaves the
watchdog armed. A quiescent shutdown attempts disarm before returning, including
when the work failed. Dropping the watchdog handle does not implicitly disarm it.

The focused host test uses the real supervision code with the existing
watchdog traits. It exercises arm refusal, unsupported hardware, feed/disarm
failures, primary-error precedence and nonquiescent shutdown. Separate first
and repeated windows check zero Rust allocator calls for error construction,
propagation and bounded rendering of the covered types, including exact TLS
causes and retained I/O sources. An allocating positive control checks that the
probe detects an owned message. The test also checks that a failed collector
frame retains its native I/O code and that replacement streams start a complete
frame without renewing the spent report interval.

Communications also keeps TLS, BLE pairing, cellular and priority failures as
typed errors. A failed TLS open leaves the identity slot empty so the next attempt
can retry. The test injects each TLS open error twice and checks the cause, empty
slot and zero allocator calls. Successful SDK setup and buffer reservation are
covered by separate TLS checks.

```sh
cargo test --locked -p nxrs-motion-tracker --test failure_paths
cargo test --locked -p nxrs-navigation-services --features telemetry
```

This covers the stated error paths, not an allocation-free or panic-safe app.
CLI validation, settings/battery setup, worker creation, shared TLS identity
initialization and the TLS SDK retain their existing resource requirements.
Logger installation and option parsing still precede runtime watchdog arming.
Some CLI and battery setup failures still construct owned diagnostic errors.
HALs that already
reduce a native failure to a fieldless enum do not expose the discarded native
code. Ordinary logging still formats on the caller; the production RAM syslog
sink below removes its console dependency. The host failure test installs
no logger and establishes no physical latency, stack-watermark, native-heap or
watchdog-reset timing guarantee.

## Full-rate gateway logs

Select `--collector-logs` with `--collector` and `--collector-pin` to deliver typed
IMU/GNSS Protobuf logs and native syslog bytes together on the authenticated IP
route. The existing communications task drains the same preallocated high-rate
capture pool used for BLE, multiplexing logs into one 768-byte bounded frame.
The producer callbacks are unchanged by the route. Without a persistent log directory, this mode owns full-rate
capture exclusively and cannot be combined with `--ble`, `--aiding-via-phone`, or
`--collector-report-secs`. Default collection and BLE peers retain their existing
protocols. Reserve the capture resources at setup; the gateway mode needs a
profile with sufficient memory for both capture and TLS.

The [generic log envelope](../../service/telemetry/README.md#structured-and-system-logs)
contains `CaptureInfo`, `SensorBatch` and raw syslog chunks. Capture begins when
the gateway authenticates. An incomplete frame is replayed from its beginning
on authenticated reconnection, and the capture pool retains the bounded backlog.
An extended outage
can exhaust the fixed capture pool, and its terminal indication marks that epoch's
loss. Successful transport writes do not acknowledge persistence at the gateway.

The selected route needs the existing capture budget (up to 44 KiB for the scalar
pool, plus the fixed Protobuf workspace) and one bounded gateway frame allocated
at startup. It reuses the 21 KiB communications worker and the native RAMLOG ring.
With the RAMLOG-only ESP32-S3 QEMU profile, matched `cargo nxrs build` outputs
were 956,915 and 978,459 linked flash bytes, and 1,043,912 and 1,045,456 unpadded
image bytes. Static DRAM (64,264 bytes) and IRAM (34,304 bytes) were identical.
The largest linked increase is the existing high-rate capture encoder and
Protobuf helpers, which the earlier no-BLE build did not need. The 60-second
[QEMU test](../../tests/nuttx-std/tracker-sim/gateway_logs.py) verified both IMUs
at 100 Hz and GNSS at 2 Hz after authentication, zero source sequence gaps
through PPP reconnect, both native and Rust syslog markers, and clean shutdown.
The independent gateway receiver validated and archived 1,038 frames (218,282
bytes), including 301 syslog chunks, with zero stream sequence discontinuities.
This is a single-core NuttX SIL profile without PSRAM. Runtime heap, peak
stack use and physical radio throughput require device qualification.

## Persistent logs on microSD

The CoreS3 tracker boots with `--log-dir /mnt/sdcard/NXRSLOG`. The board mounts an
existing FAT16/FAT32 volume on `/mnt/sdcard` when the card responds. It never formats a
card. Insert the card before boot. If no mounted directory is available the
tracker continues with live BLE and the usual diagnostics route. Other targets
can select any writable mounted directory via the same option.

The journal retains numbered files using the available card capacity, leaving a
small free-space reserve. `--log-segment-kib` sets the maximum size of each file
(default 2,048 KiB, range 4–2,048 KiB). It also bounds ordinary restart recovery
to a single active segment, independent of total retention. All admitted
IMU/GNSS Protobuf records and the single native syslog reader are recorded
locally. Configure `--collector IPv4:PORT --collector-pin SHA256 --collector-logs`
with `--log-dir` to upload synchronized records after connecting or reconnecting.
This route can run with `--ble` at the same time. The gateway must accept the
[acknowledged archive protocol](../../service/telemetry/README.md#persistent-logs-and-reconnects).
When the BLE recording has a partial frame or complete sensor batch waiting
to be sent, the communications owner defers new archive transfers on the
shared radio. A transfer already in progress can finish. The journal retains the deferred work
for later delivery, subject to its configured retention limit. The durable
receipt cursor is checkpointed against the collector certificate pin so
restarting the tracker resumes the same collector's upload.

The storage owner uses a separate capture reservation (up to 44 KiB of scalar
pool plus its fixed Protobuf workspace), one 12 KiB stack, one 4 KiB write
buffer and at most one 4 KiB upload batch. It starts only for a selected available directory. The native
RAMLOG reader moves to the storage owner; BLE still serves its existing sensor
stream. Rotated-out records and capture overflow represent explicit loss.
If storage fails, the app reports the worker error and live acquisition and
BLE continue. The shared LCD/SD SPI bus switches GPIO35 between D/C output and
SD MISO under the native SPI lock. See the
[CoreS3 storage configuration](../../docs/m5stack-cores3.md#shared-lcd-and-microsd-bus)
for native transfer and timeout behavior.

The two-core [SIL test](../../tests/nuttx-std/tracker-sim/persistent_logs.py)
uses production NuttX FAT on a fixed 512 KiB PSRAM block device. A 128 KiB file
outside the journal reduces available space. With 64 KiB segments, the journal
retired the oldest two files, kept four segments, and preserved the unrelated
file. A 60-second BLE capture delivered 6,006 and 6,007 IMU samples at 100 Hz
and 119 GNSS samples at approximately 2 Hz, with zero sequence gaps. The collector
received 6,081 and 6,021 IMU samples and 120 GNSS samples, also gap-free, through a
lost receipt and a refused PPP redial. Heap peaks were 29,008 bytes SRAM and
365,744 bytes PSRAM (excluding the fixed test disk). The storage task retained
38.3% stack headroom and the communications task 28.4%. On restart the journal
continued writing into segment 06 and preserved the free-space reserve. After two app lifetimes,
settled SRAM and PSRAM were identical at 18,128 and 13,392 bytes respectively.
The same fixture also rejects native FAT writes with `EIO` and `ENOSPC` while
both IMUs, GNSS, display, BLE export and cellular summary uploads are active.
It requires gap-free live delivery, a reported storage error and successful
archive reopening on the same test disk after removing the fault. These
controls complement the capacity-driven rotation test.
Host tests also verify that startup scans only the active segment, that a torn index or
interrupted retirement recovers safely, and that legacy logs remain readable.

Matched `cargo nxrs build motion_tracker-cores3` builds with both cores and PSRAM
admitted measured 1,431,801 to 1,469,453 load-bearing flash bytes (+37,652 B),
1,441,148 to 1,508,340 unpadded image bytes (+67,192 B, including image alignment),
and 97,760 to 97,840 static DRAM bytes (+80 B). IRAM remained at 83,200 B. The
new FAT and MMCSD code is linked into the board image; card formatting utilities
are disabled. The additional capture and filesystem worker run only if the
selected log directory is available. On the physical CoreS3 with an empty slot,
NuttX reported `ENODEV` and the tracker reported the unavailable log directory.
Both IMUs and GNSS then advanced with zero continuity gaps during startup, the
touch task started, and no storage task was present.

On the physical CoreS3, the mounted-card recovery fixture wrote one and four
segments (2,031,616 and 8,323,072 retained bytes). With an equally sized active
segment in both cases, recovery took 2,596 and 2,620 ms. Each run truncated a
partial header across a FAT cluster boundary and verified the recovered sequence
and length. Appending after recovery exercised the native FAT cluster-chain
repair. The 2 MiB segment limit leaves time within the 992-sample acquisition
reservation during restart. The available volume still determines total retention.

The same CoreS3 completed four 60-second live-sensor lifetimes with four WPA2
reconnects. Both IMUs delivered about 101.5 and 100.5 Hz with zero missed samples.
No valid GNSS fixes were exported after a cold power cycle during this run. The gateway durably received sequences 0–9,351 in order across
eight TLS sessions, including resumed uploads from the previous lifetimes.
Settled SRAM use was 91,544–91,552 bytes and PSRAM use was exactly 33,984 bytes.
The largest free blocks remained 133,552 bytes SRAM and 8,007,032 bytes PSRAM.

The earlier physical qualification used the two-file journal. The CoreS3 also
mounted a 16 GB FAT32 card with a blank FSINFO sector.
The board enables the card's dedicated ALDO4 rail at 3.3 V; the native FAT driver
uses the allocation table when FSINFO hints are invalid and leaves that sector
untouched. The SPI driver restores full-duplex word transfers after LCD-only
writes. The card was mounted at 20 MHz and the active archive grew from 27,667
bytes to 358,331 bytes over 84 seconds (3.95 kB/s). Both IMUs and GNSS advanced
with zero reported continuity gaps, the touch and storage tasks remained active,
and both cores were running.

The [physical radio fixture](../../tests/nuttx-std/tracker-radio-replay/README.md#physical-sd-recording-and-upload)
exercised both cores, the display, SD recording, and authenticated BLE and
Wi-Fi TLS upload together. The automated iPhone recorded 18,273 and 18,090 IMU
samples (101.51 and 100.50 Hz) and 360 GNSS fixes (2 Hz) in 180 seconds with
zero missed samples or interruptions. Three 12-second Wi-Fi outages recovered
and the gateway received 5,428 contiguous archive records (1,086,419 bytes),
including every phone sensor sequence and 198,930 syslog bytes. The tracker and Wi-Fi
workers exited successfully.

During the concurrent run, SRAM heap use ranged from 97,864 to 101,272 bytes
(out of 235,192), and PSRAM heap use ranged from 358,624 to 361,128 bytes
(out of 8,388,608). Minimum sampled largest free blocks were 132,992 and
8,027,416 bytes respectively. The communications stack used 16,480 of
21,280 available bytes, and storage used 7,296 of 12,056. After joining the
tracker with Wi-Fi still connected, SRAM and PSRAM use were 4,216 and 4,648
bytes above the pre-tracker snapshot.

Allocation tracing across four same-boot restarts identified the main
board-lifetime reservations. The first cross-core Espressif IPC call creates
one native task on each CPU (two 1,280-byte stacks and their task control
blocks). The kernel heap also retains the expanded task ID table, BLE
advertising and message-queue state, and native Wi-Fi management state. The
two 2 KiB BLE transport queues and synchronization state of the registered
peripheral and static sensor devices are allocated once in PSRAM. These
owners reuse their memory when the tracker restarts. Static pointer inspection
confirmed the IPC task handles and BLE queue and device owners. With allocator
backtraces enabled, the four completed lifetimes left 98,508–98,556 bytes of
SRAM heap and exactly 35,308 bytes of PSRAM heap in use after the app and
Wi-Fi had stopped. All four 40-second iPhone recordings were complete and
gap-free through one WPA2 reconnect per lifetime.

The standard allocator qualification after integrating the native Syslog
Protobuf changes exposed BLE capture pressure during background archive replay.
After adding batch-based admission, all four 40-second phone recordings passed
at approximately 101.5 and 100.5 Hz for the IMUs and 2 Hz for GNSS, with zero
missed samples. Settled SRAM use was 91,544–91,576 bytes and PSRAM use was
33,984 bytes on every restart. The largest free blocks were unchanged at
132,624 and 8,008,104 bytes respectively. The minimum product worker stack
headroom was 21.9%. Each of the four WPA2 reconnects resumed acknowledged
archive delivery.

A recorder stop waits at most ten seconds. A timeout keeps the handle available
for retry, leaves the tracker watchdog armed on a supported target, and retains
the worker's file ownership until it has exited. Card power interruption remains
a separate qualification step.

With bounded native TCP send buffers and the measured communications stack
adjustment, the matched production build added 2,224 linked text bytes,
728 static DRAM bytes. The communications worker reserves a common 21 KiB
stack, including the full-rate gateway, archive, BLE and summary delivery
paths. Physical CoreS3 radio qualification measured a 16,640-byte peak with
the previous 19 KiB reservation. The SIL coexistence budget includes the
additional 2 KiB in PSRAM (294 KiB total) and retains the 28 KiB SRAM limit.
The packed firmware image for the gateway change grew by eight bytes
because of section alignment.

## System logs through telemetry

The `m5stack-cores3-dual-imu`, `m5stack-cores3-stamp-catm` and inherited diagnostic
profiles select the [native system log](../../os/docs/syslog.md). At startup,
`logging::init` installs a static logger. Rust `log` and native NuttX syslog
share RAMLOG through standard `libc::syslog()`. The logger retains its bounded
`[LEVEL target]` line, maps severity to the native priority and can be reused
across flat NuttX task invocations. Desktop Unix uses its system log; unbound
profiles retain the standard error or embedding caller's logger.

The profile disables the native console/default/character/stream syslog sinks
and dynamic channel registration. `/dev/console` remains available for explicit
USB telemetry, the shell and interactive commands. The app's exit errors and
frame-count summary use the selected logger too. Rust's panic hook and native
fatal output are separate; this change does not redirect or qualify them.

| Resource or operation | Product bound |
| --- | --- |
| Native RAMLOG reservation | 4,104 static bytes: 8-byte native header and 4,096-byte payload |
| Rust log line | At most 256 bytes, including its final newline |
| Native formatter | 384-byte stack buffer for one bounded message and native prefixes |
| Native log reader | One OS-owned descriptor, opened during setup and retained across communications restarts |
| Drain turn | At most one 96-byte read; at most one admission attempt per 100 ms |
| Diagnostic telemetry frame | At most 113 bytes of framed Protobuf or 264 bytes of legacy NDJSON, or one 112-byte NXL1 syslog frame in the selected 768-byte gateway slot |
| Retained diagnostic work | Native ring plus the one existing in-flight telemetry frame; no additional log queue or worker |
| In-flight frame deadline | Three seconds; transport progress remains nonblocking |

The 4,096-byte payload is deliberately a power of two. The pinned RAMLOG driver
uses a naturally wrapping 32-bit byte position; configuring 4,096 *total* bytes
would leave a 4,088-byte payload and discontinuous modulo addressing at counter
wrap. The native adapter admits the qualified 4,104-byte configuration.

For legacy routes, the communications owner services sensor summaries, capture
and maps before offering a diagnostic chunk. It prefers an authenticated BLE peer that has
negotiated logs, then an authenticated collector when BLE cannot admit a chunk.
Only one destination receives each chunk. Admission checks run before reading,
so an unavailable or backed-up transport leaves bytes in the native ring.
There is no catch-up burst after a disconnection. An admitted frame keeps its
bytes through partial writes; a later summary cannot split that frame. A stalled
frame expires and its connection is retired through the existing transport
policy. The gateway log route admits a due syslog chunk before offering the next
Protobuf batch; both use the same bounded slot.

BLE advertises `syslog_version:1` and, when space permits, `syslog_protobuf:1`.
The iOS client negotiates binary log streaming on compatible firmware and saves
the same native bytes in recordings. Legacy requests continue receiving JSON.
For a compatible TLS collector over a configured IP route, add
`--collector-log-format protobuf` to the existing collector arguments. JSON
remains the default for older collectors. Sensor summaries keep their JSON
format in both cases. The unified gateway route selected with `--collector-logs`
uses its own NXL1 framing and does not require this option. See the
[telemetry wire contract](../../service/navigation/README.md#diagnostic-byte-stream).
Logs never update sensor timestamps, freshness or sample counts.

RAMLOG retention is best effort. When producers outrun the reader, old **bytes**
are overwritten; a chunk can start or end inside UTF-8 or a line, and native C
messages can interleave between their buffered writes. Both encodings
preserve the bytes they read. The sequence counts admitted chunks within this app
invocation, survives joined communications restarts, and wraps as a `u64`.
An absent Protobuf `lost_bytes` field (JSON `lost:null`) means the native
overwrite count is unknown. A sequence gap can also arise from a failed transport or a change of destination. This is a
diagnostic stream, not an audit log or an acknowledgment of remote persistence.

A configured reader that cannot open prevents normal startup. A hard read
failure stops the communications owner and retains the original I/O cause for
its existing joined-error handling; it does not retry or log on every service
turn. The sensor/display owner keeps its existing failure and watchdog policy.
No log consumer is started merely to drain the ring when no telemetry route is
active.

The native ring and logger are static; opening the reader still allocates native
per-open state and VFS resources. The sink writes one startup marker before
returning so any native first-write ring clear belongs to setup. Subsequent
Rust sink writes and 96-byte reads copy under NuttX's native critical section.
Native callers and additional readers opened outside the OS adapter can change
that cost. Arbitrary
Rust formatting code also remains caller-controlled. Host controls and the
full product build establish the stated behavior and static costs; physical
worst-case critical-section time, scheduling interference and task stack
high-water remain required device qualification. See the
[recorded investigation](../../docs/history/2026-11-29-formatting-failure-paths.md).

## Dashboard

The CoreS3 opens on the graph. Swipe down to show **IMU 1**, **IMU 2**,
**GNSS** and the pairing control in one row. Select a view, swipe up, or tap
outside the row to hide it.

Each IMU tab plots the three axes of **Accel** or **Gyro** for the last
12 seconds, sampled for display at up to 5 Hz. Readings use the sensor's
own coordinate frame. **MAP** plots up to 96 recent positions on a north-up grid with a distance
scale, current coordinates and ground speed. It prefers the qualified fused
estimate and falls back to live GNSS. The trace retains about 19 seconds of
fused motion at its 5 Hz display sampling rate. Loss of position or a change
of source breaks the trail. When a tile is available, MAP overlays a street map.
The **GNSS** tab shows receiver quality and satellite signals.

The dashboard samples the latest observation from each sensor when it redraws
or publishes telemetry. Touch events and sensor faults have their own inbox.
The BLE export receives the full stream before the dashboard downsamples it.
The tracker expires IMU readings after 500 ms and GNSS fixes after three
seconds. These display freshness limits do not stop acquisition. An explicit
GNSS no-fix report marks the position stale immediately; the next valid fix
restores it.

## GNSS street map

Open **MAP** with a usable navigation estimate or a live GNSS fix. When a source is available, the screen shows
an OpenStreetMap view with the current position and recent trail. The
offline route plot remains available during fix loss, tile loading, and
network outages.

The tracker starts at zoom 18. Use `--map-zoom 17`, `--map-zoom 16`, or
`--map-zoom 15` for a wider view. Each step up halves the width and
height of geographic coverage. Higher zooms use the same bytes per tile
and can cross more tile boundaries while moving.
The viewport centers on the selected position even when the tracker is
stationary. A neighboring tile becomes eligible for download as soon as
it enters the viewport, before the tracker crosses into it. When the
tracker is moving, it gives the tile ahead priority after loading the tile
under the marker. Loaded tiles stay visible while the others arrive. If no
matching tile is available, the dashboard uses the route plot.

A transfer carries a lossless row encoding of the 170 × 170 tile. A
fully uncompressed reply, including the palette, row lengths and header,
is 14,666 bytes. The tile matches the CoreS3 map area pixel for
pixel with the menu closed. The tracker keeps up to four complete tiles and
one partial reply. It releases off-screen tiles before a new request and
releases the cache when you leave the Map tab. Reopening the tab requests the
visible tiles it needs. Each row is stored losslessly in small blocks to limit
heap pressure during sensor export. The tracker downloads one tile at a time
and can start the next visible tile as soon as the previous one succeeds.
Replacing a request observes the five-second interval. Tile arrival wakes the
display for a redraw.
The communications worker opens a separate TLS session for a direct IP reply.
The phone or relay fetches the PNG
over HTTPS and uses HTTP caching. It lightly sharpens the raster after
resizing to preserve thin labels in the 16-color palette. Tile coordinates
reveal the approximate area of the fix to the tile source. Downloads are
limited to the open GNSS viewport.

[OpenStreetMap tile usage policy](https://operations.osmfoundation.org/policies/tiles/)

### Bluetooth through the phone

Pair in Nxrs Motion and leave the app open on the
phone. It uses its internet connection to fetch the visible tile and
returns it over the existing authenticated BLE/TLS connection. The iPhone
can use Wi-Fi or mobile data. A qualified navigation estimate supplies its
own position, source timestamp and forward heading clockwise from north.
The companion displays this separately from the raw GNSS position. The
heading is optional so older clients and bounded summaries remain compatible.

### Direct Wi-Fi

For operation without a phone, run the pinned IPv4 relay on a private,
unmetered Wi-Fi network. Select managed Wi-Fi or use an already configured
OS route. Selecting cellular with an APN disables direct map relay requests.
Use the paired phone for maps while using cellular. On a system-managed route,
the caller is responsible for ensuring the OS routes map traffic over an
unmetered connection.

```sh
python3 -m pip install 'Pillow>=10,<14' 'requests-cache>=1.2,<2'
python3 tools/tracker-map/relay.py --bind RELAY_IPV4 --cert cert.pem --key key.pem
openssl x509 -in cert.pem -outform DER | openssl dgst -sha256
```

Use a named-curve P-256 certificate and provision the fingerprint
independently. Limit access to trusted devices at the network boundary.
Tile requests authenticate the relay by pin and carry no client credentials.

```text
motion_tracker --map-relay IPV4:8444 --map-pin SHA256
```

When the phone is paired and connected, the tracker tries it first. It
uses the configured IP relay if the phone is absent, reports a fetch error,
or runs past the 25-second tile deadline.

### GNSS time aiding through the relay

An explicitly configured pinned relay can provide an external UTC hint before the
receiver has a fix. Motion Tracker checks the receiver's time-aiding capability
and uses the same communications task and one temporary dial slot for time and
map requests. A time request does not need a map key or an open viewport.

Enable time replies only when the relay deployment can supply an absolute host
clock error bound. For example, if that bound is 100 ms:

```sh
python3 tools/tracker-map/relay.py --bind RELAY_IPV4 --cert cert.pem --key key.pem --utc-error-ms 100
```

The relay samples its UTC clock after receiving the query and adds 1 ms for
timestamp quantization. `--utc-error-ms` is an operator assertion; the relay does
not establish clock synchronization or infer accuracy from `time.time_ns()`.
Omitting the option returns an explicit unavailable result. Map replies continue
to work. Configure a time endpoint independently of maps:

```text
motion_tracker --time-relay IPV4:8444 --time-pin SHA256
```

To use cellular, supply the APN as well. The time source waits for the
existing modem session to report an online route; it does not start another modem
session. A collector is optional, and its address and pin are never inferred as
time-service configuration:

```text
motion_tracker --cellular-apn YOUR_APN --time-relay IPV4:8444 --time-pin SHA256
```

The endpoint uses the OS default route. Configuring it alongside an APN explicitly
permits these bounded time exchanges over that connection. Without cellular,
existing `--map-relay` and `--map-pin` settings remain the fallback time endpoint
when no explicit time endpoint is supplied. A time-only endpoint never serves as
a map fallback, and direct map requests remain disabled when cellular is selected.

Each fresh authenticated connection carries one query and one response. The
device timestamps the query write and complete reply on its own monotonic clock.
Navigation's `aiding::TimeSample` converts that causal exchange into `TimeAid`,
adding the full exchange delay, local timestamp error and drift allowance to the
source error. It makes no assumption about symmetric network delays. A Busy
admission retry preserves the original receipt timestamp and uncertainty.

The current coarse-initialization policy allows a 12-second exchange, at most
12 seconds of advertised source error, and a 12-second hint lifetime. It assumes
at most 1 ms of elapsed-timestamp error and 1,000 ppm of additional local clock
error per measured interval. These are conservative policy bounds, not measured
physical clock accuracy. Failed or unavailable acquisition retries at the existing
30-second relay backoff. Cellular acquisition permits at most two started TCP
dials during the active GNSS session. A failed connection, authentication error,
unavailable reply or link loss still spends its attempt. The final admitted
exchange can finish and deliver a hint. Restarting communications does not refill
the allowance; a new GNSS session starts a new allowance. Unmetered retries retain
the existing backoff without this attempt cap.

PPP loss retires the active time transfer, including a loss that recovers before
the communications task observes the intermediate state. An unfinished dial is
reaped after its bounded connect returns, without blocking the communications
loop. No time request is scheduled while the route is offline. A complete fresh
hint already awaiting receiver admission and an admitted receiver command keep
their original lifetimes across link loss. Further time requests stop when the receiver reports
UTC or completes the first seed. An obsolete network query releases the shared
relay slot; already-admitted receiver work still has its completion reconciled.
This startup gate does not treat receiver UTC as independent clock evidence.
The retained HAL result remains distinguishable from a successful source query.

The receiver owns delivery and its result. The M9 reports a complete write as
`Unconfirmed`, which does not prove receiver use or a faster fix. Aiding does not
set device UTC, change the telemetry clock anchor, or refresh observation health.
Source failure leaves autonomous acquisition running. System-clock discipline
continues under [device-time synchronization #490](https://github.com/yongkyuns/nxrs/issues/490).

The source shares the relay request slot. Enabling it on the cellular route
allows one additional socket and TLS context alongside BLE and the collector.
The request and reply carry 30 bytes
in total; carrier traffic also includes TLS, TCP and PPP overhead, so this is an
attempt limit rather than a byte quota.

The same pinned relay works over an existing Wi-Fi or cellular IP route.
To use the paired iPhone's
connection instead, enter the relay's IPv4 address and port in the iPhone
tracker pairing screen before scanning the code and add
`--aiding-via-phone` on the tracker:

```text
motion_tracker --aiding-via-phone --time-relay IPV4:8444 --time-pin SHA256 --aiding live
```

The phone forwards bytes to the configured endpoint over the authenticated BLE
session. The tracker still checks the relay certificate pin and uses the same
request, response, timeout, and receiver-admission logic. UTC comes from the configured relay. A phone disconnect retires the exchange.
Phone routing also uses the two-attempt session budget because its network may be metered. Sensor export
and tiles keep their existing framing, and older peers continue to pair without
phone aiding. `--aiding-via-phone` applies to aiding only. A configured cellular collector continues to use PPP.
Nxrs Motion can also send the existing summary format directly to a pinned TLS
collector through the iPhone's IP connection, with no modem configured on the
tracker. Configure that destination in the app's Device tab.

#### Time protocol

Write the 13-byte query `NXT1` followed by nine zero bytes. The query has a distinct
magic and the same length as a map request. The relay validates it before sampling
UTC; it performs no map fetch for this operation. Read one 17-byte response:

| Bytes | Meaning |
| --- | --- |
| 0–3 | `NXT1` |
| 4 | Status: zero is available, one is unavailable |
| 5–12 | Signed big-endian Unix UTC milliseconds |
| 13–16 | Unsigned big-endian absolute error in milliseconds, including timestamp quantization |

An unavailable response contains zero UTC and error fields. A fresh connection
provides request correspondence, so this protocol needs no request counter.
Unsupported framing, incomplete replies and timeouts produce no hint.

### Live and predicted satellite assistance

The same communications owner can download an opaque receiver-compatible
assistance package and transfer it through the GNSS session's existing aiding
handle. The receiver advertises its preferred format, supported products and
maximum size. Application and navigation code forward that format identifier
without interpreting satellite messages or naming a receiver vendor.

Choose the assistance product explicitly:

```text
motion_tracker --aiding-relay IPV4:8444 --aiding-pin SHA256 --aiding live
motion_tracker --aiding-relay IPV4:8444 --aiding-pin SHA256 --aiding predicted --aiding-days 7 --aiding-cache CACHE_PATH
```

Add `--cellular-apn YOUR_APN` to use managed cellular. The aiding endpoint options
are aliases for `--time-relay` and `--time-pin`; there is one endpoint and one
shared relay request slot. A configured map relay is also an endpoint fallback
on routes where direct map access is enabled. No provider credential or
provider URL belongs in the device command. Configure the
[relay's source adapter](../../tools/tracker-map/README.md) separately.

`live` downloads current assistance and injects it immediately. `predicted`
downloads assistance for future days; its default requested horizon is seven
days. The generic request accepts 1–255 days, while each provider can support a
smaller set. The public relay source serves the live product. A provisioned
AssistNow source supports GPS predictions for 1, 3, 7 or 14 days. The relay
returns unavailable for unsupported requests.
Product and storage policy are separate: a cached live ephemeris is not
predicted assistance. This implementation caches only the predicted product.

An explicit `--aiding-cache` path enables one bounded record on an already
mounted writable filesystem. A complete download is written through a temporary
file and rename. The record includes format, product, length and an integrity
check, with no inferred orbital expiry. File timestamps and download time are
not validity evidence. Cache I/O failure leaves immediate injection available;
the public cache API returns the error to callers that require persistence.
No filesystem is mounted or flash area provisioned by the app.

On a later GNSS session, a readable cache replaces the orbit download. The app
first uses a currently qualified reference from its existing clock owner when
one is available. Otherwise a configured relay supplies a fresh, small `NXT1`
time sample. The driver selects the current predicted epoch; stored
initialization timestamps are never replayed. If the receiver rejects the bytes
as stale or inapplicable, the next bounded network attempt downloads new data.

Cache-only operation needs no relay, modem or BLE connection:

```text
motion_tracker --aiding predicted --aiding-cache CACHE_PATH
```

The clock owner currently qualifies UTC from GNSS PPS and a matching usable
capture-time fix. It exports the original reference and its uncertainty with a
five-second maximum age, including conservative clock-correlation and drift
bounds. The communications owner rechecks that age before each cache admission.
Busy admission, or a hint expiring before admission, returns the same allocation
and consults the latest reference on retry; it does not preserve a revoked hint
or renew its expiry. Spending the network-attempt budget still permits a later
qualified local reference to submit an unconsumed cache. A valid local
reference suppresses a redundant network time request. Cache-only operation
uses the existing communications worker and does not initialize TLS.

Clock qualification is scoped to the active tracker lifetime. Restart, suspend,
an unqualified wall-clock/RTC value, or receiver UTC without PPS and a matching
fix cannot authorize cached injection. With no qualifying source, ordinary
navigation continues without sending the cached bytes. This therefore does not
yet provide cold-start cached assistance from a retained RTC. A transaction
that expires after receiver admission is bounded by the existing receiver
deadline; without a relay, the cache is reconsidered on the next tracker start.
The reusable APIs also accept another caller's qualified local or phone time.

Motion Tracker owns the gateway exchange and predicted-data cache in
[communications/aiding/source.rs](src/communications/aiding/source.rs). The downloader
steps a caller-authenticated `Read + Write` stream on the existing communications
worker. Each poll performs at most one transport operation and reads at most
1024 body bytes. The portable GNSS HAL exposes `TimeSample::into_aid` and
`AidingHandle::try_submit_artifact` for qualified input from any source.
Applications can use another source by supplying a compatible complete
`Artifact` and a fresh `TimeAid` to the same HAL API.

The wire envelope is versioned as `NXA1` and checks the echoed format, product
and body length before allocating. Motion Tracker limits downloads and cached
payloads to the lower of the receiver's advertised bound and the app's budget.
The budget is 40 KiB, or 24 KiB with `--cellular-apn`, including when aiding
uses the phone. Request a shorter prediction with `--aiding-days` if the relay's
package exceeds the budget. One allocation moves from the download or cache
to the receiver owner. Busy admission returns it unchanged. There is no
payload queue, second full-size copy, new permanent
worker or new dial stack.
The previous aiding completion must be consumed before another submission.

Orbit acquisition has a 45-second deadline, distinct from the 12-second
time-only exchange. Cellular use permits at most two started source dials per
GNSS session, each with at most 24 KiB of assistance body. TLS and network
overhead are additional. Incomplete downloads are discarded on link generation
change, timeout or cancellation. Complete downloads already awaiting admission
and admitted GNSS work retain their original lifetimes. Receiver UTC does not
retire orbit assistance. Failed aiding leaves normal navigation running.

The first receiver implementation is the
[M9 MGA1 adapter](../../driver/ubx/README.md). It validates the complete
artifact before writing, regenerates current initialization time, selects
predicted records by date, and interleaves bounded writes with normal NAV/PPS
reads on the existing receiver owner. Its completion is `Unconfirmed`: full
transport delivery does not prove receiver acceptance or a faster fix. A fresh
provisioned service response and physical receiver timing remain separate
qualification from the controlled software fixtures.

### Tile protocol

The tile ID is the OpenStreetMap zoom and XYZ coordinates. Zoom is 15
through 18. Both coordinates are unsigned big-endian integers less than
`2^zoom`.
On BLE, the tracker includes an optional `"tile":[zoom,x,y]` field in its
dashboard snapshot. On the notification service, it sends tile requests
after the client's existing sensor export request. The companion returns
each tile on the same TLS connection while the tracker sends sensor
batches in the other direction. The legacy dashboard service also accepts
tile replies. Over IP, the tracker opens one pinned TLS 1.3 connection per
request, writes the 13 bytes `NXM5 | zoom:u8 | x:u32 | y:u32`, and reads one
response. Both paths use the same response bytes.

| Bytes | Meaning |
| --- | --- |
| 0–12 | Request header, including zoom and the requested X and Y |
| 13 | Status byte. Zero is success, one is temporarily unavailable |
| 14–45 | On success, 16 big-endian RGB565 palette entries |
| 46–215 | 170 row lengths in bytes, north row first. Each length is 1–85 |
| 216 onward | Rows in order, with no padding. An unavailable response has no body |

A row of 85 bytes packs the left pixel in the high nibble and the right
pixel in the low nibble. Shorter rows encode runs. Each byte stores the
run length minus one in the high nibble and the color index in the low
nibble. Expand each row to exactly 170 pixels. Split writes into TLS
chunks of at most 1,024 bytes. The tracker renders complete responses
matching its viewport. USB and cellular telemetry omit the map field.

## CoreS3 and M135 setup

| Input | Wiring |
| --- | --- |
| IMU 1 | CoreS3 BMI270 at `0x69` on the internal I²C bus |
| IMU 2 | M135 BMI270 on the same bus, with SW4 selecting `0x68` |
| GNSS | M135 NEO-M9N at 921,600 baud, with the module TX on M5-Bus pin 15 and RX on pin 16 |
| Display | Built-in ILI9342C panel on SPI2 |
| Touch | Built-in FT6336 on internal I²C at `0x38` |

Attach the M135 antenna for an outdoor fix. The CoreS3 display binding targets
the ILI9342C. M5Stack's August 2026 revision uses ILI9342E and needs separate
qualification. See the [CoreS3 pin map and revision
history](https://docs.m5stack.com/en/core/CoreS3) and the
[M135 switch and pin map](https://docs.m5stack.com/en/module/Module_GNSS).

Turn on M135 SW2 to route PPS to GPIO10. Motion Tracker sets the system UTC
clock automatically once per boot when a matched PPS pulse and position fix
are available. It slews subsequent small corrections and enters holdover if
GNSS evidence grows stale. IMU and GNSS capture still use the shared monotonic
clock. The final summary from `motion_tracker --frames 60` reports UTC status.

The `m5stack-cores3-dual-imu` profile uses both CPUs, 8 MiB quad PSRAM at
40 MHz, and concurrent BLE/WPA2 station support. The 32 KiB instruction cache
and 64 KiB data cache are the default for the qualified concurrent workload.
Kernel allocations use internal SRAM and user allocations have a separate
PSRAM heap. Its 1,024-byte GNSS receive ring holds about 11 ms of continuous
traffic at 921,600 baud (8N1). The Stamp Cat-M profile retains 2,048 bytes for concurrent
radio loads. Physical qualification of PPP plus BLE and Wi-Fi together remains
separate from the BLE/WPA2 replay.

The dual-IMU profile reserves 16 KiB at flash offset
`0xf00000` for NuttX named settings. Use a dedicated firmware layout with that
region available. The app stores its versioned report interval under
`motion.interval`. The default is 200 ms and an explicit update accepts
100–2000 ms. Settings contain no location history or credential material.

```sh
python3 upstream/mbedtls/fetch.py
cargo nxrs build motion_tracker-cores3
```

The CoreS3 release profiles inherit the NuttX immediate-abort policy. To
capture a panic report, build with `--trace-only-backtrace` or use the
`cores3-tracker-diagnostics` profile. In that build, use `set RUST_BACKTRACE full`
in NSH to print raw Rust panic addresses. Keep the matching `nuttx/nuttx` ELF for
offline symbolization with `xtensa-esp32s3-elf-addr2line -f -C -e nuttx/nuttx <address>`.

The default CoreS3 build uses the `m5stack-cores3-tracker` profile, which
inherits the dual-IMU hardware configuration and starts Motion Tracker
directly at power-up. The application entry uses its registered task stack
and priority. For interactive commands, build the shared hardware profile
with its NuttShell entry instead:

```sh
cargo nxrs build motion_tracker-m5stack_cores3_dual_imu
```

After loading the interactive firmware, run at the NuttX console:

```text
motion_tracker
motion_tracker --interval-ms 500 --frames 20
motion_tracker --frames 20
motion_tracker --battery
```

Use the bounded runs to confirm each IMU is live, the interval survives restart,
and acquisition can close and reopen. Swipe down and open **GNSS** to see
satellites, signal strength by constellation, estimated accuracy, and PDOP.
The chart shows up to 24 strongest signals, including while the receiver
searches for a fix. Open **Map** for the route and position. For a bench
capture, add `--stream-usb`. That option
includes precise coordinates while a fix is fresh and emits one versioned JSON
object per line. The first and second entries in `imu` are the onboard and
module sensors. Each live entry carries the source sequence, monotonic timestamp
and whether it represents capture or reception. The IMU entries include nominal
sample period, acceleration
in m/s² and angular velocity in rad/s. Live GNSS entries include latitude and
longitude in degrees and speed in m/s. The dashboard's speed is in km/h.
On NuttX the profile's console queues each JSON line as a whole. If there is
too little room for a line, the tracker retries it and keeps only the newest
waiting sample. A line stalled for three seconds ends USB capture. Restart the
command to resume the capture.

`motion_tracker --battery` prints one AXP2101 reading and exits. It reports
the estimated charge percentage, the direction of charge and whether
external power is available. A missing pack or unavailable estimate has
its own status. The command can be run from the NuttX shell before starting
the live dashboard.

## Live iPhone data over Bluetooth

1. With Motion Tracker running, swipe down and tap **Pair**. **Cancel** closes the QR
   panel and ends that pairing attempt. The `--ble` option opens the same panel
   at startup.
2. Open [**Nxrs Motion**](../../clients/ios/MOTION.md) on the iPhone.
   Tap **Scan pairing code** and point the iPhone at the CoreS3. Allow camera
   and Bluetooth access when prompted.
3. The app shows both accelerometers, GNSS status, and location when a fix is
   fresh. It clears stale readings and reconnects to the paired tracker after a
   temporary drop or when you return to the screen. The iPhone saves an authenticated pairing in its device-only Keychain.
   Disconnect pauses the connection, and Forget tracker removes the saved key.
   Reconnect and app relaunch reuse it while the firmware key remains valid.
   If the phone needs to scan again, tap **Pair** on the CoreS3 after it
   disconnects. The board opens the menu automatically.

The CoreS3 sends the latest dashboard snapshot at up to 1 Hz. A newer phone
can negotiate independent compact navigation updates at up to 10 Hz, bounded
by the selected estimator's actual publication cadence. Current iPhone
builds use the notification service and request binary sensor data after
TLS pairing. The authenticated notification stream carries dashboard, sensor
and optional position updates.
The matched 390-second CoreS3 replay builds for compact position delivery add
652 bytes of linked flash text and 16 bytes of read-only data, with unchanged
static RAM. The communications owner retains the additional 29-byte frame
allowance and cadence state in its existing worker. Physical sustained
position rate and stack high-water measurements remain separate qualification.
Between dashboard snapshots it waits on BLE progress and transport deadlines.
With older firmware, the app shows **Dashboard only**. Earlier clients can
still read the dashboard using the original service and 20-byte GATT reads.

The export sends each received IMU sample at the configured 100 Hz and each
valid GNSS fix at 2 Hz on the dual-IMU CoreS3 profiles. The GNSS driver verifies
a 500 ms navigation period in receiver RAM and restores the previous
configuration on shutdown. The phone shows acceleration and gyroscope for
both IMUs, recent fixes on the map, observed rates, and sequence gaps. A
setup-time capture buffer covers the declared transport stall while a receiver
catches up. If the buffer fills, the tracker delivers queued samples and reports an
incomplete export. Sensor acquisition and the display continue. The phone
also marks an export incomplete if it detects a sequence gap.
A terminal sensor failure closes the export connection and prevents a new
export until the tracker restarts. The phone records the interruption using
the existing format. Loss of GNSS fix alone does not end export.

The reserved slots are shared by all sources, so an idle sensor does not strand
another sensor's capacity. Records preserve each source's order; independent
sources can interleave differently from their callback arrival order. Capture
uses one exclusive publisher per acquisition callback and one consumer on the
existing communications worker. The consumer encodes published scalar records into a bounded frame, releasing
slots as records are admitted. Transport I/O uses the completed frame.

`tracker-comms` services recording on BLE readiness, a partial-batch
deadline of at most 40 ms or 75 ms depending on the wire version, and any
required transport retry. The telemetry service uses the negotiated BLE
payload size to pack timed exports into fewer notifications. This keeps the
existing wire format and capture pool. See [packet-aware sensor
export](../../service/navigation/README.md#packet-aware-sensor-export). Providers or pending
operations that need polling retain the 15 ms retry. Sensor faults and capture
lifecycle changes attempt an immediate wake. Export preserves per-source order.

Export-capable runs reserve the pool before starting sensors and retain it
between recordings and communications-worker restarts. The requested Rust heap
ceiling for this pool is 44 KiB, including pool control storage. Its separate
clock/wake state, allocator overhead, transport buffers and task stacks have
their own costs. A headless run without `--ble` reserves no export pool; a run
with a display reserves one so **Pair** can start export later. The
[capture policy](../../service/navigation/src/telemetry/export/policy.rs) rejects resolved IMU rates
that cannot fit a 4.5-second stall plus 64 burst records. At two 100 Hz IMUs
and the current 2 Hz GNSS profile rate, the pool reserves 982 slots (two slots
per full GNSS fix), plus five slots per temperature-capable IMU for 1 Hz logging.
The dual-BMI270 CoreS3 reserves 992 slots within the same 44 KiB ceiling. This
budget accounts for the measured radio-credit stalls during combined BLE and
Wi-Fi operation; it stays fixed for the acquisition lifetime.
GNSS rate is an explicit profile assumption because its portable device API
has no rate query. Actual traffic beyond capacity still closes with the first
missing source and sequence.

On disconnect, the worker cancels admission and retires records without
waiting for a paused producer. A new export request stays pending until every
old publication retires; other communications work continues. The same pool
supports 131,071 successful export opens in one acquisition lifetime and then
returns an exhaustion error instead of wrapping its session identity. The
[concurrency contract](../../docs/concurrency-event-communication.md#motion-tracker-observations-and-capture)
describes the scheduling and qualification boundaries.

The BLE-only CoreS3 profile reserves 32 native I/O buffers with a 400-byte
payload. This saves 13,312 bytes of static RAM compared with 64 buffers.
The Stamp Cat-M profile keeps 100 for concurrent BLE, PPP and TCP buffering.

Pairing uses TLS 1.2 PSK with `TLS_PSK_WITH_AES_128_GCM_SHA256` and the
identity `nxrs-tracker-v1`. Both peers authenticate using a generated 256-bit
key. Each transport lease lasts one hour. The display shows **Linked** or
**Paired** after authentication. On a profile without an admitted credential
provider, the key is temporary and the session ends after the hour.

With a credential provider, the tracker loads its versioned pairing record
before starting acquisition or communications. On first setup it generates a
key using the TLS entropy provider and verifies the written record before
starting BLE or any app-owned IP session. The local **Pair** action reveals
the code. A provisioned tracker resumes advertising on subsequent launches
and starts a fresh bounded transport lease after expiry. A failed or malformed
credential read disables BLE until corrected, while sensor acquisition
continues. Restored pairing uses the same key and a new authenticated
connection; an interrupted sensor recording retains its loss marker.

To revoke the stored key, stop Motion Tracker and run
`motion_tracker --forget-pairing` as a standalone local command with radio
sessions quiescent. The command deletes only the pairing record and checks that
it can no longer be read. A restarted tracker generates a replacement key
and requires a fresh QR scan.

The default profile requires protected credentials. The optional
`tests/profiles/cores3-tracker-development-pairing.toml` admits
unencrypted named NVS for development device testing only. It does not qualify
protected flash custody. No credential is written during capture. Build this
qualification profile with `cargo nxrs build --app motion-tracker --profile
cores3-tracker-development-pairing`.
The matched CoreS3 tracker builds linked 1,996 additional bytes of flash text
and 96 additional bytes of read-only data for the development provider, with
identical static RAM sections. Pairing retains one shared 32-byte key and
uses the existing communications worker. Protected-store restart behavior and
the cost of first-use credential writes still require physical qualification.
This pairing suite has no forward secrecy. The NuttX random device checks the Bluetooth PHY state under
the vendor mutex before sampling. Physical entropy and throughput qualification
remain separate from the firmware build.
[Espressif RNG requirements](https://docs.espressif.com/projects/esp-idf/en/stable/esp32s3/api-reference/system/random.html)

The BLE UUID prefix is `3CB1DE6E-A955-49B7-BE4F-C4572D3F`. The notification
service uses suffixes `3420` (service), `3421` (ingress) and `3422` (egress).
Each notification starts with a little-endian 32-bit offset into the
connection's ciphertext. The phone holds later bytes in a 2 KiB window when
a notification goes missing. It delivers contiguous bytes to TLS and reports
the next offset as an ingress write command prefixed with `01`.
Before TLS, the phone tests its direct ATT write size (up to 244 bytes) with
an acknowledged, zero-padded `04` probe. In this mode, each ciphertext
write starts with `03` and a little-endian 32-bit stream offset. The phone
keeps up to four writes in one window and asks for a response on the last
write. The tracker rejects a gap and discards duplicate bytes. A rejected
tail causes the phone to replay the same window. The connection ends if a
write remains unconfirmed for two seconds.

If the tracker rejects the window probe, the phone tries `02` for larger
acknowledged writes. A tracker that rejects both probes uses the original
20-byte write size. Both fallback modes prefix ciphertext with `00`.
The tracker keeps up to 2 KiB of unacknowledged ciphertext. After
180 ms without acknowledgment progress, it waits for native queued and
in-flight ACL packets to drain, then resends the oldest notification. During
active export the phone retries its cumulative acknowledgment after 60 ms
without another acknowledgment write. If the acknowledgment advances only through that notification, the
tracker retries the remaining bytes for receivers that discard them after a
gap. The original dashboard service uses
the unchanged `3400`, `3401` and `3402` UUIDs and handles, and is advertised
in the scan response. Dashboard snapshots retain the v1 NDJSON
layout shared with USB. Live readings keep the legacy `received_ms` field
on the device's monotonic clock. USB adds `timestamp_us` and `time_source`.
Corrected BMI270 samples and PPS-aligned GNSS fixes use `capture`. Other
readings use `reception`. Each reading has `utc_ms`
in Unix milliseconds after the first valid GNSS UTC solution, or `null`
before that. All three outputs share one UTC offset for the run, anchored to
the first valid GNSS UTC solution and its device timestamp. An offset anchored
to a UART reception includes UART latency.
BLE summaries may additionally contain a `position` object with
`timestamp_us` (the selected estimate's physical epoch), `lat_deg`, `lon_deg`
and the one-based `imu` number. The navigation owner supplies only its
fresh, aligned and usable selected estimate, including during a receiver
outage while that estimate remains qualified. The raw `gnss` reading
continues to describe the receiver. The communications owner reads the latest
position when encoding a summary and omits it when unavailable or when
the optional field would exceed the existing 768-byte frame. A compatible
read/write BLE client can subscribe to compact 10 Hz position frames using the
[telemetry protocol](../../service/navigation/README.md#compact-position-stream).
Each 100 Hz IMU lane publishes its estimate every ten samples. The display
reads the existing freshness-checked navigation snapshot, with no added worker
or reader buffers. Binary sensor
recordings, USB and cellular summary layouts are unchanged. The position
reader uses one additional setup-time triple buffer (estimated 320 bytes on
CoreS3 from its payload and cache alignment), reserved only with BLE export.
It adds no worker or runtime allocation. Physical stack and heap high-water
for this addition remain to be measured.

Binary recordings encode the same monotonic timestamps at millisecond resolution.

The notification dashboard advertises `imu_scale_bits`. It contains one
pair of IEEE float32 scale bit patterns per IMU, or `null` for a float-only
source. New clients request timed export with `4e 58 52 53 03`. The batch
starts with `a5 03`, a little-endian 16-bit payload length and a signed
64-bit UTC offset. An offset of `i64::MIN` means UTC is unavailable.
The offset plus the sample's monotonic timestamp gives the absolute time
unless the sample was received before the UTC anchor.

A data batch carries up to 16 scalar capture slots (one per IMU sample and
two per extended GNSS fix). The low five bits of the tag
identify IMU 1, IMU 2 or GNSS as 1, 2 or 3. The first record for a
source, one after a sequence gap, or one with a time delta above 255 ms
carries a 32-bit sequence and a
64-bit monotonic timestamp in milliseconds. When bit 7 is
set, the record instead carries an 8-bit time delta from that source's
previous record in the batch and advances its sequence by one. Bit 5
marks samples received before the UTC anchor. Bit 6 marks six signed
16-bit IMU counts. Multiplying each group of three counts by its scale
reconstructs the same float32 values used by the navigation filter.
The alternate IMU payload is six float32s. Both use acceleration then
gyroscope in X/Y/Z order. GNSS sends float64 latitude and longitude and
float32 ground speed. A five-byte payload contains only the source and
sequence of the first missing sample. Multibyte values are little-endian.

A notification peer may request `NXRS 05` after the dashboard advertises
`export_version:5` to receive the schema-defined Protobuf sensor batches,
including complete GNSS fixes. See the [Protobuf sensor export](../../service/navigation/README.md#protobuf-sensor-export)
contract and generation workflow. Current phone and browser clients continue
to negotiate their supported protocol versions.

The `NXRS 01` and `NXRS 02` requests still select the original 32-bit
timestamp layouts. Version 1 uses full float records and an empty overflow
payload. Version 2 also accepts delta headers and identifies the first
missing source and sequence.

BLE and cellular use the telemetry stream publisher. Each connection keeps
one frame in progress and preserves its accepted bytes through partial writes.
Motion Tracker schedules ordinary BLE summaries at the greater of its report
interval and one second. A changed map request may be advertised immediately;
an accepted advertisement also spends that summary interval. An offer declined
by a busy transport does not spend the allowance. During recording, the BLE
operation bounds summary admission and how long a ready sensor batch can defer
it. Sensor faults can bring a slower report forward,
while respecting the one-second minimum; a fault arriving earlier remains due
when that allowance opens. Snapshot sampling runs only after queue admission.
Collector cadence is owned by `collector::Reports`
and survives replacement of its TLS stream.

Each sensor HAL publishes latest readings from its acquisition task.
Telemetry combines the independent readers without depending on navigation.
The dashboard and communications worker read them on independent deadlines.
During full-rate export, the sensor workers also admit ordered samples to the
bounded capture queue. The communications worker encodes each batch after
dequeueing and posts link changes to the dashboard inbox. The dashboard keeps
one strip buffer and runs at the profile's background priority on NuttX.

## Stamp CatM cellular

The `m5stack-cores3-stamp-catm` profile adds the M5Stack S003 (SIM7080G) to
CoreS3 + M135. It uses the Stamp’s TX pad **JP2** to CoreS3 GPIO7 and the Stamp’s
RX pad **JP4** to GPIO13. JP1 and JP3 must stay open with GNSS using M-Bus
pins 15 and 16. The Stamp UART is 115200 8N1. Check the M135 PCB revision
against the [M135 schematic](https://m5stack-doc.oss-cn-shenzhen.aliyuncs.com/561/SCH_Module_GNSS_V1.0.pdf).
The [Stamp documentation](https://docs.m5stack.com/en/stamp/Stamp_CatM)
covers SIM and antenna installation.

```sh
cargo nxrs build motion_tracker-m5stack_cores3_stamp_catm
```

Use your carrier’s IPv4 APN. Provide the collector’s IPv4 address, TLS port and
SHA-256 fingerprint of its DER-encoded leaf certificate as 64 hex digits.

```text
motion_tracker --cellular-apn YOUR_APN --collector IPV4:PORT --collector-pin SHA256
```

The collector receives v1 NDJSON records with `"kind":"summary"` and bounded
`"kind":"syslog"` diagnostic chunks. Each summary
carries two IMU health strings in `imu`, `imu1_received_ms` when live, and the
latest GNSS fix or its health state. Raw IMU samples stay on the local USB and
BLE paths. Map tiles travel over BLE or the unmetered Wi-Fi relay.

By default the tracker starts at most one upload per minute, with a
288-byte limit per record including the newline. That caps summary payload
at about 0.42 MB per day during continuous operation. Carrier usage also
includes TLS, TCP and PPP traffic. Set `--collector-report-secs 1..86400` to
change this interval independently of the dashboard and BLE cadence.
Reconnects preserve the rate limit and never replay a backlog.

The TLS 1.3 stream is one-way. Use a named-curve P-256 collector certificate
and provision its fingerprint through a trusted channel. The pin authenticates
the collector. Device authentication at the collector requires separate
enrollment. Use `--cellular-apn YOUR_APN` on its own to bring up PPP for diagnostics.

A lost PPP session is torn down and redialed by the cellular HAL, which wakes
communications when link state changes. The tracker reconnects a lost collector
session over the existing link when possible. Retry delays increase from one to
at most 30 seconds. The tracker samples current readings when a report is due
and keeps one record in flight. BLE and cellular share one TLS owner task while
acquisition and the dashboard continue independently. An idle collector on PPP
wakes when the modem delivers inbound IP traffic, when the next report or TLS
lease is due, or after 100 ms to check for local TCP faults that generate no
inbound packet. Connecting, handshaking and pending writes retain the 15 ms
service cadence.
The Stamp profile uses bounded NuttX TCP write buffering. The unbuffered sender
waits for acknowledgments even on a nonblocking socket, which can delay BLE
when TCP retransmits. The buffered sender queues writes in a fixed kernel pool.
A modem that cannot recover command mode reports the fault and stops redialing.

The PPP worker services UART reads while a write is pending. It retains one
partial write and one packet awaiting TUN in its existing buffers. At 115200
8N1, the UART's 4,095 usable receive slots hold about 355 ms of unread data.
Longer sustained backpressure can still cause receive loss. Paced duplex tests
in ESP32-S3 QEMU cover this path. Live Stamp timing remains to be measured.

Returned display, touch, USB diagnostic and communications-start errors disable
the affected output and leave acquisition running. An unavailable modem does
not prevent BLE pairing. Errors are logged; there is no automatic output restart.

The CoreS3 tracker uses a 30-second hardware watchdog. The previous eight-second
timeout was shorter than the modem's roughly 10.2-second cleanup sequence. The
tracker feeds after a report iteration and once before blocking cleanup, then
disarms only after its workers finish. This leaves cleanup margin at the cost of
a longer reset delay for a genuine stall. Missing GNSS fixes and cellular
retries leave the watchdog fed. Blocking native calls still rely on this timer.
The interactive image boots to NSH after a reset. The next tracker launch logs
the hardware reset cause and can start a fresh BLE pairing session.

The [simulator qualification](../../tests/nuttx-std/tracker-sim/README.md)
exercises the full tracker and a local collector over PPP. The
[CoreS3 and Stamp test](../../tests/nuttx-std/tracker-hardware/README.md)
checks BLE delivery and TLS recovery on a real carrier. That test has not yet
been run on hardware.

## Logging and diagnostic measurements

The standalone tracker installs an `Info` runtime log filter. It reports reset
causes, cellular state changes, authenticated collector connections and faults
through operational `Info`, `Warn` and `Error` messages. Hosted runs retain an
already installed logger. The application uses the `log` crate's default
compile-time policy.

The telemetry service records BLE export queue high-water, reserved capacity and maximum
service-gap measurements in ordinary builds and logs them at `Info` when an
export session ends. The application's `probe` feature exposes the telemetry
capture and pooled messaging instrumentation hooks used by qualification:

```sh
cargo nxrs build motion_tracker-m5stack_cores3_dual_imu \
  --overlay tests/profiles/motion-tracker-probe.overlay.toml --out target/tracker-probe
```

A profile with `diagnostics = true` also selects these hooks through the
application's diagnostic metadata. Native tracing and heap probes remain
controlled by the profile. Capture cleanup, overflow handling and fault
reporting belong to the normal telemetry path.

## Record sensor data on iPhone

Connect from Motion Tracker and wait for **Sensor export**. Tap **Record Sensor
Data**, then **Stop Recording** and **Share Last Recording**. Use **Browse
Recordings** to share previous files. Recordings can contain precise location
and stay in the tracker’s local app storage until shared.

The tracker Swift module writes decoded full-rate measurements as versioned
NDJSON. Each sample carries its stream identity, tracker reception time,
sequence and sensor values. UTC is included when available. Sequence gaps and
connection interruptions are recorded explicitly. An interrupted recording can
resume on the same tracker clock and is marked incomplete when saved.

[Replay the file through the NuttX IMU and GNSS device models](../../tests/nuttx-std/tracker-sim/README.md#replay-an-iphone-recording).
