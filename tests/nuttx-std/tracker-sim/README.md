# Tracker simulation on NuttX

The qualification image runs a single-core ESP32-S3 NuttX kernel in Espressif
QEMU. It uses the production Rust device composition, HALs and `std` runtime.
UART and IP traffic pass through NuttX’s drivers. The two UART peers run on the
Mac and the remaining test devices attach at NuttX’s driver lower halves.

| Model | Driver path exercised |
| --- | --- |
| SIM7080G | ESP32-S3 UART2, SIMCom AT commands, PPP, NuttX TUN, IPv4/UDP |
| NEO-M9N | ESP32-S3 UART1, UBX configuration, fix decoding and rate restoration |
| Two BMI270s and AXP2101 | NuttX I²C character driver and separate device addresses |
| ILI9342C | NuttX SPI character driver and RGB565 write |
| FT6336 | NuttX FT5x06 I²C polling and touch input drivers |
| Settings flash | NuttX RAM MTD with flash semantics and its NVS driver |

Run from the repository root with the normal Nxrs ESP32-S3 tool environment.
Build Espressif QEMU's `xtensa-softmmu` target at revision
`093b0c343e5457f16ead57d89cf2a75361cf3acf` for the UART2 character backend.
Apply the QEMU patches before building. They model core 1 RUNSTALL and
prevent UART receive timers from firing on an empty FIFO.
[Espressif QEMU setup](https://docs.espressif.com/projects/esp-idf/en/latest/esp32s3/api-guides/tools/qemu.html)

```sh
git -C /path/to/espressif-qemu apply \
  "$PWD"/upstream/qemu/patches/*.patch
```

## Modem and device qualification

```sh
python3 tests/nuttx-std/tracker-sim/run.py --build-dir target/tracker-sim
```

Put the built `qemu-system-xtensa` on `PATH`, or pass
`--qemu /path/to/build/qemu-system-xtensa` and
`--qemu-data /path/to/source/pc-bios` for an uninstalled source build.

The runner uses private local UART sockets and disables QEMU networking.
The modem initially retains online data mode across a processor reset. The
firmware must time out its AT probe, recover after one ignored escape, then
escape to command mode and request hangup before dialing. Pass `--modem-cancel` to
verify joined stop during the first escape without dialing. The model recognizes
escape bytes outside framed PPP packets; physical
guard and hangup timing remain board qualifications. The modem then refuses the first
dial and drops one IPCP reply on the next attempt
to check retransmission. It returns a UDP payload, then terminates the
established PPP link. The runner verifies that joining the failed session
preserves the link-loss error and that a new session transfers UDP data and
stops cleanly in the same boot. The GNSS model verifies the requested configuration and its
restoration. It sends the test fix when the qualification program confirms
that the GNSS event stream is open. The peer then withholds navigation reports
while keeping UART and configuration transactions active. The HAL must report
`ReportTimeout`, restore the receiver, and permit a joined reopen. The device checks read both IMUs, verify
battery state, draw a pixel, receive a touch and store a record through NVS.
Touch checks that the default name and profile alias identify the same device,
that named and default opens both return `Busy` while it is acquired, and that
joining allows reopening while the old session value remains alive. The
ESP32-S3 QEMU workflow runs this fixture through the native FT5x06/input driver;
physical touchscreen timing remains separate qualification.

Pass `--gnss-readiness --wall-clock` to run the focused UART readiness and report-progress checks
on the same image.
The UART1 receiver model withholds a configuration readback after applying the
new rate. The guest verifies the one-second timeout, restores the original
rate, and reopens the receiver in the same boot. The focused mode checks
delayed reports at 1.4 and 2 second intervals, a duplicate fix, a conflicting
no-fix report for the accepted epoch, a corrupt checksum, a new no-fix epoch,
and a split valid fix. The guest must receive the expected reports with no
terminal fault until the peer deliberately stops sending. Use wall-clock timing
for this peer-driven jitter test to leave the host time to respond. The normal
accelerated fixture still checks UART silence. A separate native NuttX FIFO
is filled to `EAGAIN` to verify that buffered input cannot satisfy a write-only
poll and that draining the FIFO restores write readiness.

Single-core NuttX sets `RUNSTALL` in `SYSTEM_CORE_1_CONTROL_0` at boot.
The QEMU patch models that register bit and holds the second core out of
its boot ROM polling loop. With `-icount shift=7,sleep=off`, QEMU advances
straight to the next scheduled interrupt when both cores are idle. The
profile uses periodic NuttX ticks. [QEMU clock implementation](https://github.com/espressif/qemu/blob/093b0c343e5457f16ead57d89cf2a75361cf3acf/accel/tcg/icount-common.c#L291)

The runner times the guest's 10-second Rust sleep and the full qualification
against host monotonic time. The full timing starts at the NuttX shell command
and ends at its reported exit status. `--wall-clock` runs the same checks with
QEMU's wall clock. Physical scheduling latency requires a hardware measurement.

On Apple Silicon, the same firmware and `--shift 7` passed on three fresh
boots with the original QEMU build and 20 with the patched build.

| Host elapsed time, median | Original QEMU | Patched QEMU |
| --- | ---: | ---: |
| 10-second guest sleep | 2.731 s | 0.119 s |
| Full qualification | 5.131 s | 0.304 s |

The patched wall-clock control also passed. The timings above used the
RUNSTALL patch before the UART receive-timeout patch was added.

The dashboard fixture also checks UART1 lifecycle when built for ESP32-S3
SMP. It opens and reopens the GNSS UART on each core, with every close pinned
to the peer core. This exercises IRQ ownership using the native NuttX UART
driver. In the coexistence build command below, select
`--profile esp32s3-qemu-tracker-smp --kconfig-enable ESP32S3_SYSTIMER_CLOCK`.
Boot that image and look for `PASS: GNSS UART reopened after cross-core close`
before the shell prompt. Apply `tests/profiles/cores3-trace.overlay.toml` to
this SMP qualification to also check shared performance timestamps against
monotonic time on both CPUs. Look for `PASS: shared performance timestamps on
both CPUs`. Three boots with 8 MiB of modeled PSRAM passed the eight
cross-core observations. This measures the emulator, with physical clock
access latency still to qualify. The standard coexistence profile runs the existing
shell-based restart heap check on one core.

## Headless one-IMU tracker

The acquisition fixture registers one modeled BMI270 on NuttX's I²C driver
and exposes NSH over UART0. It exercises the same IMU HAL used in
the tracker. The verifier checks live readings, a clean exit and reacquisition
in the same boot.

```sh
cargo nxrs build --manifest-path tests/nuttx-std/tracker-sim/logging/Cargo.toml \
  --target esp32s3_qemu_tracker_headless \
  --target-c-source tests/nuttx-std/tracker-sim/devices.c \
  --target-c-source tests/nuttx-std/tracker-sim/native_init.c \
  --out target/tracker-headless
node tests/nuttx-std/tracker-sim/headless.mjs \
  target/tracker-headless/nuttx/nuttx.merged.bin target/tracker-headless/report.json
```

### Route system logs to a rotating file

The logging qualification profile extends the one-IMU profile. Its boot
fixture mounts TMPFS and starts the Rust archive as a separate NuttX task
before starting NSH. The task installs the Rust `log` adapter for NuttX
`syslog` and drains RAMLOG at `/dev/kmsg` using a blocking file read. The same
headless tracker runs as a separate NSH invocation.

```sh
cargo nxrs build --manifest-path tests/nuttx-std/tracker-sim/logging/Cargo.toml \
  --target esp32s3_qemu_tracker_logging \
  --target-c-source tests/nuttx-std/tracker-sim/devices.c \
  --target-c-source tests/nuttx-std/tracker-sim/logging/init.c \
  --out target/tracker-logging
node tests/nuttx-std/tracker-sim/headless.mjs \
  target/tracker-logging/nuttx/nuttx.merged.bin target/tracker-logging/report.json
```

The archive keeps `/logs/system.log` and one rotated `system.log.1`, up to 512
bytes each. Rotation preserves byte order and can split a log line. TMPFS is
volatile, and the kernel RAMLOG can overwrite unread data during a burst.
The verifier checks the boot SYSLOG marker before the tracker runs, the
modeled driver’s SYSLOG markers, the IMU HAL's Rust log records
during two tracker runs, and retention after repeated rotations. Tracker
measurements use the typed snapshot stream. [Desktop and browser qualification](../../logging/README.md)

## Full dashboard and BLE/TLS

Build the production `motion-tracker` app for the simulator. Python 3.13
or newer must expose OpenSSL's PSK client callback in `ssl`.

```sh
python3 -m venv target/tracker-peer
target/tracker-peer/bin/python -m pip install bumble==0.0.236 Pillow==13.0.0 zxing-cpp==3.0.0
cargo nxrs build motion_tracker-esp32s3_qemu_tracker_dashboard \
  --target-c-source tests/nuttx-std/tracker-sim/devices.c \
  --target-c-source tests/nuttx-std/tracker-sim/dashboard_init.c \
  --out target/tracker-dashboard-sim
target/tracker-peer/bin/python tests/nuttx-std/tracker-sim/dashboard.py \
  target/tracker-dashboard-sim/nuttx/nuttx.merged.bin
```

The peer sends touch contacts through the emulated FT6336, reads the SPI
panel pixels and decodes the actual pairing QR code. Bumble supplies a
virtual controller on UART2/H4 and an independent central. NuttX owns the
guest Bluetooth host and GATT. OpenSSL acts as the TLS-PSK client and
verifies the decrypted tracker schema. Pairing keys stay in process memory.

When replaying an archived build, keep its matching `nuttx` ELF and `.config`
or `resolved.config` beside `nuttx.merged.bin`. The runner uses the effective
configuration to set QEMU's PSRAM size. Without the configured PSRAM, the
firmware can stall during NuttX startup before any sensor or BLE work begins.

The scenario checks tab selection, QR cancellation and rotation, rejection of
the old key, authenticated telemetry, a paused BLE reader, reconnect, rendering adjacent tiles sent over BLE across a simulated boundary, GNSS
freshness and recovery, battery state, and a clean app restart with preferences
retained. The dashboard uses `-icount shift=5,sleep=off`. Use
`--wall-clock --frames 42 --timeout 70` for a shorter real-time control.

The scenario passed on five fresh Apple Silicon QEMU boots. The 99-second guest
report window took a median of 5.22 seconds on the host, and the entire scenario
took a median of 5.66 seconds. The wall-clock control passed separately. The
`shift=7` stress run exceeded the application's IMU freshness budget during
panel rendering, so the full-dashboard scenario uses `shift=5`.

The standalone modem and dashboard/BLE scenarios each use UART2. The combined
scenario below uses a separate RAM UART for BLE. Physical RF, native phone
behavior and persistence across power cycles require hardware.

## Full tracker and TLS upload over PPP

Build the production app with the modem model on UART2. The collector uses
Python 3.10+ with TLS 1.3 and an ephemeral P-256 certificate generated by
`openssl`. A second QEMU process with user networking forwards the guest
collector port through `nc` to the loopback listener. It supplies peer TCP
without requiring a privileged host network interface. The runner uses
OpenBSD netcat's explicit EOF half-close on Linux and the system netcat's
default half-close on macOS. Both retain the server-to-guest reply direction.

```sh
cargo nxrs build motion_tracker-esp32s3_qemu_tracker_upload \
  --target-c-source tests/nuttx-std/tracker-sim/devices.c \
  --target-c-source tests/nuttx-std/tracker-sim/dashboard_init.c \
  --out target/tracker-upload-sim
python3 tests/nuttx-std/tracker-sim/upload.py \
  target/tracker-upload-sim/nuttx/nuttx.merged.bin \
  --qemu /path/to/patched/qemu-system-xtensa --network-qemu qemu-system-xtensa --wall-clock
```

The runner rejects the first dial, closes the collector socket, terminates
PPP, then drops all PPP traffic on the open UART after recovery. The cellular
HAL sends an LCP Echo-Request every five seconds and reports link loss after
three unanswered probes. The runner measures detection in guest time and
recovery to the first fresh TLS upload in host time. USB and the collector
take independent snapshots, so the checks align them by acquisition time.
USB verifies advancing readings from both IMUs and GNSS through both outages.
The synthetic BMI270s fill their FIFOs at 100 Hz in guest monotonic time.
Repeated reads in one sample period leave the sample count unchanged.
The collector verifies fresh, bounded summaries at the one-second test cadence. A fresh boot
with a wrong pin must upload zero records. LCP echoes check the PPP peer.
The [physical bench](../tracker-hardware/README.md) measures carrier
connectivity beyond the modem.

The **ESP32-S3 QEMU** CI workflow builds the patched emulator with
`tools/build-tracker-qemu.sh` and runs the same command with `--wall-clock`.

### Production RAM syslog delivery

The ordinary upload fixture above observes diagnostic timing on the console.
The separate RAM-only profile selects the actual production syslog HAL and
native ring (4,104 bytes total, 4,096 payload); it does not install the
headless archive fixture or a test logger.

```sh
cargo nxrs build motion_tracker-esp32s3_qemu_tracker_ram_syslog \
  --target-c-source tests/nuttx-std/tracker-sim/devices.c \
  --target-c-source tests/nuttx-std/tracker-sim/dashboard_init.c \
  --out target/tracker-ram-syslog
python3 tests/nuttx-std/tracker-sim/ram_syslog.py \
  target/tracker-ram-syslog/nuttx/nuttx.merged.bin \
  --qemu /path/to/patched/qemu-system-xtensa --network-qemu qemu-system-xtensa \
  --wall-clock
```

The independent collector must receive the RAMLOG startup marker, the native
BMI270 configuration marker and a Rust TLS-online diagnostic on the same
authenticated connection alongside live IMU/GNSS summaries. None may appear
on the console. The peer then explicitly terminates PPP and requires a fresh
Rust diagnostic and advancing sensor summaries on the replacement TLS
connection. A fresh boot using an incorrect pin must deliver no application
bytes, including an incomplete frame. Collector protocol errors reach the test
owner, including valid JSON that is not an object. USB reports and a clean
shell exit remain independent checks.

The oracle only joins adjacent chunks within one connection. Native overwrite
loss remains unknown; seeing the markers does not prove a complete log stream.
The runner retains received records and console output with the linked image.
The ESP32-S3 QEMU workflow runs this gate in addition to the original PPP
timing and coexistence gates. Physical interrupt-off duration, actual producer
latency, BLE delivery under radio load and crash retention remain distinct
qualification tasks.

## BLE telemetry during PPP loss and reconnect

This profile keeps the Stamp model on UART2 and connects the virtual BLE
controller through NuttX's RAM UART. The tracker runs both TLS connections
with its existing production code.

```sh
cargo nxrs build motion_tracker-esp32s3_qemu_tracker_coexist \
  --features probe \
  --target-c-source tests/nuttx-std/tracker-sim/devices.c \
  --target-c-source tests/nuttx-std/tracker-sim/dashboard_init.c \
  --out target/tracker-coexist-sim
target/tracker-peer/bin/python tests/nuttx-std/tracker-sim/coexist.py \
  target/tracker-coexist-sim/nuttx/nuttx.merged.bin \
  --qemu /path/to/patched/qemu-system-xtensa --network-qemu qemu-system-xtensa
```

The explicit `probe` feature exposes telemetry capture and pooled messaging
instrumentation hooks for qualification. The BLE export high-water,
reserved capacity and service-gap measurements are part of the normal telemetry
path, including their `Info` log. Native diagnostics remain controlled by the
profile.

The simulated phone scans the dashboard QR code, authenticates and starts
full-rate export while a cellular TCP payload is held. After both links deliver
live data, the Stamp terminates PPP and refuses redial until the phone has
received at least four fresh snapshots. After PPP recovers, the model drops SYN packets
through one collector dial deadline and checks for gap-free BLE samples during
the wait. The collector must then receive fresh records over a new TLS connection.

After TLS delivery resumes, the Stamp model withholds a data segment and its
retransmissions for at least 3.2 seconds measured by the independent USB
stream. The default wall-clock run requires BLE delivery during that wait,
rejects gaps above 2.5 seconds between BLE records, and checks that the
collector receives fresh data again. Use `--shift 3` for a faster continuity
check. Accelerated timings include the effect of QEMU's virtual clock on the
host-driven BLE controller.

The ESP32-S3 QEMU workflow runs `--export` against the notification service.
To exercise packet-aware batching with a larger controller data length, add
`--acl-payload 251 --extended-gnss`. This selects extended GNSS and position
frames, and reports transmitted notification counts, ciphertext bytes, records
and maximum notification payload. The default 27-byte controller continues to
exercise the narrow-link path. For a short matched comparison, use
`--export --packing-only --extended-gnss --acl-payload 251 --export-seconds 20 --ppp-reconnects 0`.
The full export scenario retains repeated reconnect and resource checks.
For Protobuf version 5, generate the independent Python peer decoder from the
service schema before running the fixture:

```sh
mkdir -p target/tracker-proto
target/tracker-peer/bin/pip install grpcio-tools==1.76.0 protobuf==6.33.6
target/tracker-peer/bin/python -m grpc_tools.protoc -I service/navigation/proto \
  --python_out=target/tracker-proto service/navigation/proto/sensor.proto
PYTHONPATH=target/tracker-proto target/tracker-peer/bin/python \
  tests/nuttx-std/tracker-sim/coexist.py target/tracker-coexist-sim/nuttx/nuttx.merged.bin \
  --export --protobuf --acl-payload 251 --export-seconds 60 --ppp-reconnects 1 --timeout 480
```

It adds CPU work to display SPI transfers while both IMUs, GNSS and cellular
TLS stay active. It paces the BLE ciphertext at 5.5 kB/s, with a 4.8 kB/s
interval matching the slower physical link trace. It withholds three bursts of
controller transmit credits and injects notification and acknowledgment loss.
During the 4.8 kB/s interval, it drops ten isolated notifications spaced by
5,500 new ciphertext bytes. Each drop consumes its scheduled link time and
controller completions still arrive. This covers a replay loop that can stall
export even with the link up. A receiver that discards data after a gap
also has to recover during the legacy export reconnect.
The test requires contiguous sequences, queue recovery, an advancing cellular
stream, and one UTC mapping for sensor records on BLE, USB and cellular TLS.
A full-rate run also requires the requested span of sensor timestamps. After
the scheduled BLE faults, the Stamp terminates PPP and refuses redial while
the same authenticated BLE stream continues. Both IMUs and GNSS must export
fresh data at their configured rates during the outage. The collector must
receive fresh sensor records over a new TLS connection after PPP redial, and
BLE samples must advance past that recovery without sequence gaps. CI checks
three outages; `--ppp-reconnects` selects the number of outages on the same
stream. The second recovery also withholds TCP SYN packets through a collector
dial timeout before allowing TLS to reconnect.
A legacy export reconnect uses the same pairing key.

The full-rate test uses the product's 4.5-second capture retention budget plus
64 burst records. At 100, 100 and 2 Hz this reserves 982 slots. The firmware
reports the actual capacity and the test requires spare capacity at the observed
high-water mark. An independent USB snapshot of each source supplies a guest-clock
reference for receiver backlog. Observed lag must fit the retention budget and
return to within two USB report intervals (one second) after each scheduled BLE
stall and at stream completion. Count, sequence continuity, source-clock span
and rate are checked independently of host elapsed time. The four-second
dashboard freshness gate also uses the guest source clock and requires each
snapshot to advance. Host receive intervals, paced-notification scheduling delay,
and the maximum interval between BLE service calls are reported for diagnosis.
Host timeouts still bound a stalled test. This avoids using CI runner scheduling
latency as a firmware deadline while preserving the real bounded-delivery
requirements. The existing heap, stack and guard checks remain mandatory.

The coexistence profile uses an 8 MiB PSRAM user heap, matching the physical
CoreS3 memory arrangement. The dashboard runner selects QEMU memory from the
effective firmware configuration. This permits the same bounded fusion, export
and TLS storage reservations while retaining the internal heap for native work.
The coexistence image also enables NuttX stack coloration, the stack monitor,
and a 256-byte scheduler guard. During `--export` and `--tiles`, the harness checks
the peak touched stack against the usable capacity for the tracker and its
workers, including both IMU tasks. The full resource qualification also checks
the native Bluetooth, work-queue, idle and console stacks and the stack monitor
itself. It warns below 20% free and fails below 15% free. The same workload runs
with the hardware watchdog armed. The native stack monitor only publishes rows
with both procfs stack fields read successfully. A worker may exit during a
sample; that observation is skipped while earlier valid peaks and the complete
active-worker sample requirement remain enforced.

The coexistence fixture asks the existing low-priority work queue to sample
NuttX's kernel SRAM (`Kmem`) and user PSRAM (`Umem`) heaps with the normal
allocator locks. It retains seven scalar fields per heap, including used/free
bytes, historical peak, largest free block, and used/free block counts. The
host requests snapshots through qtest before link loss, during refused redial
and the TCP dial timeout, and after each TLS recovery. Five connected samples
per observation window distinguish retained memory from ordinary in-flight
traffic. After the first connected recovery, subsequent recovery windows must
recover the warm live allocation count and return below the warm historical
peak. Connected TLS sessions can vary slightly in allocation sizes and
free-block layouts. Every active sample must keep free space outside the
largest free block below 1 KiB SRAM and 20 KiB PSRAM. These budgets account
for the measured 480 B and 17,336 B peaks during reconnects and failed dials.
The two heap walks are separate observations and may reclaim deferred frees; they are
resource diagnostics, not a simultaneous memory snapshot or a physical timing
benchmark.

After the long export, one warm-up and three checked complete tracker lifetimes
each start the display, both sensors, fusion, BLE, PPP and a TLS collector. Each
rejects an invalid BLE export request, recovers the authenticated export with
notification loss, and forces a refused PPP redial and TLS recovery while
export continues. Each app must shut down successfully. The checked active
windows use the same recovery requirements as the long export. The joined
`/proc/meminfo` samples are taken after the stack monitor task has retired.
Both heaps must return to the warm used and free bytes and allocation-block
count, with no smaller largest free block or increase in free-block count. The historical peaks must stay within explicit
28 KiB SRAM and 294 KiB PSRAM budgets throughout the test (including the extra 2 KiB
for the common communications stack). These budgets
allow modest transient variation above the measured 25.3 KiB and 286.5 KiB
peaks. The largest free PSRAM block must remain at least 44 KiB for the next capture
reservation. The structured observations and stack peaks are retained in
`coexist.resources.json` even when a check fails. QEMU then touches the last
word of the console task's guard and requires the scheduler to assert.
On an interrupt-driven switch the assertion reuses the outgoing task's saved
registers to report the fault.

The [application's firmware metadata](../../../app/motion-tracker/Cargo.toml)
reserves 16 KiB (16,384 bytes) for the `motion_tracker` entry/display task.
This adds 1,536 bytes to its previous 14,848-byte reservation;
the communications and acquisition worker budgets are unchanged. At revision
`66c57797`, the [retained coexistence run](https://github.com/yongkyuns/nxrs/actions/runs/45913615465)
reported a 12,352-byte touched peak in all 46 samples of that task, with 14,328
usable bytes and only 1,976 bytes (13.8%) free. The observed requested-to-usable
difference is 520 bytes.
The same headroom gate had already failed in the [merged fixed-reader run](https://github.com/yongkyuns/nxrs/actions/runs/45894819103),
with 12,236 bytes used and 14.6% free.

Keeping the retained peak and observed 520-byte difference fixed, 16 KiB projects
15,864 usable bytes and 3,512 bytes (22.1%) free. These projected values are budget
arithmetic; the export and map workloads still measure actual usable capacity
and touched peaks. A host regression replays the old failure and checks that the
declared entry budget covers the retained peak at the existing 20% target. The
15% rejection floor, worker checks and native memory safeguards remain in force.

Separate export runs on
[`main` at `5511a6c9`](https://github.com/yongkyuns/nxrs/actions/runs/45895997638/job/140169914131)
and [PR #453 at `9a0a6329`](https://github.com/yongkyuns/nxrs/actions/runs/45902015775/job/140189801518)
left 1,864 bytes (13.0%) and 1,656 bytes (11.6%) free, respectively, from the
same 14,328-byte usable capacity. Their higher observed peak of 12,672 bytes
projects 3,192 of 15,864 usable bytes free (20.1%) with the same 16 KiB
reservation and observed 520-byte difference. This is a separate historical
budget projection, not a new native measurement.

The later [export run at `3e841457`](https://github.com/yongkyuns/nxrs/actions/runs/45919882637)
measured 3,448 of 15,864 usable entry-task bytes free (21.7%). All tracked
workers passed the headroom gate. Three restart/export cycles recovered
251,528 B of free heap and a 113,352 B largest free block; the deliberate stack
guard corruption was detected. These are results for that revision's `--export`
workload. They do not replace the separate map measurement or qualify later
source changes. The extra 1,536 B is a requested runtime task reservation, not
an increase in the historical linked product's measured static SRAM.

The current merged source still requires fresh `--export` and
`--tiles --tile-write-loss` runs with the existing stack, heap recovery,
20 KiB largest-free-block, watchdog and guard checks. The extra task stack
comes from the heap, so stack headroom alone cannot qualify the change.
Physical CoreS3 qualification remains a separate gate.

For a five-minute export soak with three PPP outages and the repeated complete
lifecycle checks, pass `--export --export-seconds 300 --ppp-reconnects 3 --timeout 660`.

The same coexistence firmware supports `--source-faults --wall-clock`. The
fixture keeps both IMUs active, sends valid GNSS no-fix epochs, restores position
reports, then withholds UART reports. It verifies the reported source fault,
the two healthy IMUs, and recovery by reopening the tracker.
The runner repeats the fault sequence and checks that the export catches up
after each minute. CI runs one sequence.

CoreS3 production qualification uses the physical display, both IMUs at
100 Hz, GNSS at 2 Hz and a cellular TLS collector while a physical iPhone
receives the stream. Compare source sequence ranges against the phone's
decoded counts. The firmware reports queue high-water, capacity and maximum time
between BLE service calls when the session ends. Check that the queue
drains after a stall and that the worst supported load leaves sustained
capacity for recovery. The current 982-slot reservation covers the configured
4.5-second stall and 64-record burst allowance at the nominal source rate.

On the unbuffered TCP build, this control reproduced a 4.02-second BLE gap and
zero records during the hold. With bounded TCP writes enabled, three
wall-clock boots each delivered BLE records during the hold. The longest
receiver gap was 1.55 seconds and TLS telemetry resumed after release.

Run the same combined fixture with `--tiles` to test map delivery while
PPP is online. It verifies the cellular-capable profile refuses direct IP
map configuration and the PPP listener receives no map traffic. The BLE
client supplies both tiles during full-rate export. The test checks the
panel on both sides of the boundary and requires consecutive sample
sequences throughout the transfers.

### Cellular GNSS time aiding

Use the same coexistence image for the external UTC source. The fixture shares
one forwarded TCP destination between collector NDJSON and NXT1 time replies on
separate authenticated TLS connections. It holds the time reply until BLE and
the collector both deliver live IMU reports, exercising three simultaneous TLS
contexts with the existing pool and stack limits.

```sh
target/tracker-peer/bin/python -m unittest discover -s tests/nuttx-std/tracker-sim -p test_time_aiding.py
target/tracker-peer/bin/python tests/nuttx-std/tracker-sim/time_aiding.py \
  target/tracker-coexist-sim/nuttx/nuttx.merged.bin \
  --qemu /path/to/patched/qemu-system-xtensa --network-qemu qemu-system-xtensa \
  --case valid unavailable wrong-pin truncated delayed receiver-utc ppp-loss \
  --timeout 120
```

Every case uses wall-clock pacing and keeps NAV-PVT traffic flowing with an
invalid fix and no receiver UTC until the controlled source phase ends. The M9
model independently decodes MGA-INI-TIME_UTC framing, checksum, calendar,
reference flags and accuracy on the actual GNSS UART. It sends no MGA ACK.
The valid case checks that the encoded estimate and uncertainty enclose the
controlled source's time interval, and that the injection creates neither a fix
nor a telemetry clock anchor. Normal NAV-PVT fixes then resume on BLE and the
collector. This qualifies transport and encoding, not physical clock accuracy,
receiver acceptance, TTFF or energy savings.

The failure cases require no UART seed after pin rejection, unavailable or
truncated replies, exchange expiry, receiver UTC retirement or PPP loss. The PPP
case allows one remaining attempt after recovery and observes beyond the next
30-second retry interval to check that the two-attempt cellular budget stays
exhausted. BLE must keep delivering through the outage and the collector must
recover. Each case checks normal teardown and GNSS configuration restoration.
The valid case also checks the existing stack-headroom guard. Logs and failure
register sidecars sit beside the matching coexistence image.

### Failure registers and matching firmware

The ESP32-S3 QEMU workflow runs for pull requests targeting any branch, including
stacked pull requests. It checks out the pull request's exact head commit, so
the product image and retained provenance identify that source. Push and manual
runs use their event commit. A queued workflow establishes trigger coverage;
the export and map assertions must finish before that revision is qualified.

The separate `--tiles` run at `3e841457` failed before the first complete panel
frame. Its retained log contains 32,338 repeated
`xtensa_debug_handler: Unhandled debug cause 0x8` messages. The originating
fault remains unresolved: the old artifact omitted register state and the
matching coexistence firmware. A successful export run does not establish
that map startup passed.

On a scenario failure, [the dashboard runner](dashboard.py) now retains its QMP
connection, requests that the guest stop, and dumps registers from both emulated
cores before cleanup. The sidecar beside the console log, such as
`tiles.failure.json`, records the original exception, QMP version, image/ELF
paths, whether stopping succeeded, register text and partial diagnostic errors.
Inspect `DEBUGCAUSE`, saved exception PCs including `EPC6`, `EXCCAUSE` and
`EXCVADDR` against that run's ELF and link map. A BREAK can occur in an exception
vector, so the current handler PC alone need not identify the original fault.

The console reader raises `GuestFaultError` on the first complete line beginning
`xtensa_debug_handler: Unhandled debug cause `. Raw console bytes are flushed
before parsing, and a console fault takes precedence over a simultaneous scenario
timeout. This requests the failure snapshot promptly instead of waiting for the
panel deadline while the exception repeats. It does not guarantee that the
original exception registers survive until the guest stops. The intentional
stack-guard assertion remains an expected control and is not intercepted.

The [ESP32-S3 CI artifact](../../../.github/workflows/nuttx-qemu.yml) retains
these sidecars with the upload/coexistence ELF, map, merged image, resolved
configuration/profile, binary hashes, ABI report and provenance. Use the pinned
tracker emulator above and the matching product files when reproducing a fault;
a standard-library qualification image is a different application. Diagnostics
are best effort: an unavailable monitor or artifact write adds context without
replacing the original failure. Successful runs keep their existing assertions,
and the five-second complete-frame deadline is unchanged. The new capture path
prepares diagnosis; it is not a fix or a passing native map result.

## Replay an iPhone recording

Share an NDJSON file from **Motion Tracker → Recordings**, then build the
native simulator and pass the file to its runner.

```sh
python3 tests/nuttx-std/tracker-sim/native.py --build-dir target/nuttx-sim-tracker \
  --replay /path/to/recording.ndjson --log target/nuttx-sim-tracker/replay.log
```

The runner validates the archive and stages it in a temporary fixture mount.
It starts playback when both BMI270 models are configured and the UART peer
has acknowledged GNSS configuration. IMU FIFO frames and GNSS fixes follow
the shared tracker reception timeline at 1× speed, including FIFO batches and
gaps. The console log contains the tracker’s normal USB reports. The runner
checks that both modeled FIFOs drained their recorded counts and that the UART
peer sent all fixes.

The archive begins with a version-1 `motion-tracker` header and ends with
an explicit completion record. Sample rows preserve original sequences and
optional UTC. The native drivers assign new sequences and reception timestamps
during playback. IMU values are quantized to the profile’s BMI270 range.
The GNSS peer reconstructs position, speed and available UTC through UBX. During
long gaps between recorded fixes, it sends no-fix navigation reports at the
configured cadence after one missed epoch. These reports carry no invented fix
or UTC and do not count toward the recorded fix total. The dashboard similarly
uses no-fix reports for a signal outage. A silent UART is tested separately as a
device failure.
Samples with repeated timestamps retain their source order and share a due time.

The fixture accepts finalized recordings marked incomplete and preserves their
missing intervals. It rejects empty archives and requires a valid footer.
NuttX scheduling and device-read timing still affect when tasks observe samples.

## Recorded navigation and resource qualification

### GNSS outage with BLE and PPP/TLS in QEMU

The coexistence workflow also builds the normal tracker in the diagnostic
profile with the recorded device overlay. It selects the inclusive 1330–1570 s
window of the Covered-parking urban drive recording. Both IMU workers consume the same
23,881 measured samples at approximately 99.5 Hz, and the GNSS worker consumes
364 measured fixes at 2 Hz outside the recorded 59-second outage. The original
capture clock and missing fixes are preserved. No reference estimates are
used to initialize the filter.

`fusion_coexist.py` opens an authenticated BLE export on the production UI and
establishes collector TLS over the emulated modem. Playback uses float v3
records because the recorded devices have no calibrated integer count scale.
The peer limits ciphertext delivery to 8 kB/s. It checks every exported sequence, timestamp and measurement against the
prepared binary. The backlog deadline measures the age of the oldest pending
recorded sample, preserving the gap between actual GNSS fixes. A source-clock
deadline initiates a PPP loss before, during,
and after the GNSS outage, with a forced TCP dial timeout during the outage.
Both IMUs must continue exporting while redial is refused. During GNSS loss,
the phone and collector must observe stale GNSS; the filter must continue
advancing both inertial poses and recover usable estimates when fixes return.

The diagnostic run uses the native heap-request hook and the existing resource
observer to record SRAM and PSRAM requests, including allocations immediately
released and failures. The fixture verifies a transient allocation on each
heap before accepting measurements. QEMU and CoreS3 profiles share the network
resource overlay, including 32 NuttX message nodes, fixed file and socket object
pools, and bounded descriptor and TCP/UDP connection counts. The TLS identity
reserves a handshake arena before its first connection. The cellular session
retains its UART across PPP retries. The test checks socket creation, closure
and file pool exhaustion without shared heap requests before starting playback.
It requires zero native heap requests from communications, the cellular owner,
acquisition, fusion, touch, the tracker app and native BLE transmit tasks
throughout connected replay, including all three PPP/TLS reconnects. It also
reports the TLS arena peak and requires that all SDK arena allocations retire.
The counters are independent of the RAM trace buffer. Wi-Fi is disabled in
this ESP32-S3 QEMU hardware model. The Wi-Fi HAL's mock-provider fault tests
cover its portable state machine, and physical radio qualification covers WPA2
association and native driver behavior.

In this replay, the 16 KiB TLS arena peaked at 9,872 bytes including allocation
headers. Its live allocation count in bytes returned to zero on identity
retirement. All guarded workers made zero shared-heap requests throughout
connected playback. Across the three reconnects, SRAM and PSRAM heap use
remained at 23,984 and 304,592 bytes respectively at every resource sample.
After shutdown both heaps returned to their warm-up usage and block counts.
Both IMUs exported at about 99.5 Hz and GNSS at 2 Hz when fixes were available,
without missed export sequences or estimator continuity resets. These results
exercise the bounded pools at the replay's offered load. The native BLE
overload paths and physical radio drivers require separate qualification.

The BLE measurement ends nine seconds (two capture stall budgets) before
the recorded EOF, when normal playback source retirement closes the export
session. The joined fusion summary still must account for every input in
the selected recording with zero continuity resets or rejected samples. A short warm-up
lifetime establishes native resource ownership before the complete replay.
The same SRAM/PSRAM peak budgets, active recovery checks, joined heap checks,
and stack headroom floors used by the other coexistence scenarios apply.

```sh
python3 tools/prepare-sensor-playback.py --source /path/to/imu_gnss_fusion \
  --window 1330 1570 --output target/tracker-fusion-input/outage.bin
EXTRALINKCMDS='--wrap=sched_note_heap_request' cargo nxrs build motion_tracker-esp32s3_qemu_tracker_diagnostics \
  --overlay target/tracker-fusion-input/outage.toml \
  --overlay tests/profiles/motion-tracker-probe.overlay.toml \
  --target-c-source tests/nuttx-std/tracker-sim/devices.c \
  --target-c-source tests/nuttx-std/tracker-sim/dashboard_init.c \
  --target-c-source tests/nuttx-std/tracker-sim/heap_requests.c \
  --out target/tracker-fusion-sim
python3 tests/nuttx-std/tracker-sim/fusion_coexist.py \
  target/tracker-fusion-sim/nuttx/nuttx.merged.bin \
  --recording target/tracker-fusion-input/outage.bin --allocation-check \
  --qemu /path/to/patched/qemu-system-xtensa \
  --network-qemu /path/to/qemu-system-xtensa \
  --log target/tracker-fusion-sim/coexist.log
```

The single-core NuttX guest uses the production services, display, BLE host
and PPP/TLS path with recorded sensor devices. The test establishes estimator
continuity and resource behavior in SIL. Independent sensor accuracy and
physical dual-core radio behavior need separate measurements.

### Complete-drive qualification

`fusion_playback.py` checks the measured IMU/GNSS playback overlay prepared by
`tools/prepare-sensor-playback.py`. The overlay uses normal Motion Tracker
startup and the two existing IMU acquisition workers. Each estimator processes
the same recorded IMU stream, so this qualifies two-lane compute load and
lifecycle. It does not establish independent-sensor redundancy or navigation
accuracy. The older iPhone replay above does not retain the velocity, accuracy
and capture timing required by this check.

Retain the exact firmware, its SHA-256, resolved profile/configuration, source
revision and exporter JSON sidecar. Run the whole recording at its original
rate. Capture decoded production RAM-log text continuously through the existing
diagnostic transport; a final dump of the 4 KiB ring cannot cover the drive.
For a console-only diagnostic run with no communications reader, drain
`cat /dev/kmsg` from the existing shell at least once a second. Do not add a
console syslog sink or run two readers against the same ring.

For NuttX resource observations, use the existing
[CoreS3 diagnostic build and shell](../tracker-hardware/tracing.md). Enable
`SYSTEM_STACKMONITOR` in the qualification configuration and retain its effective
setting. Keep stack coloration enabled and start `stackmonitor_start` before
the tracker. Retain the following shell output before startup, while both
estimators have initialized, and after acquisition and fusion have joined:

```text
echo NXRS_PLAYBACK_HEAP before
cat /proc/meminfo
motion_tracker --interval-ms 200 --frames 10800 &
echo NXRS_PLAYBACK_HEAP active
cat /proc/meminfo
echo NXRS_PLAYBACK_HEAP after
cat /proc/meminfo
stackmonitor_stop
```

The commands show observation boundaries; wait for initialization before the
active sample. The bounded tracker command runs for about 36 minutes, allowing
the complete recording to finish before the app exits. Wait for that exit and
the joined fusion summary before taking the after sample. Continue draining the
RAM log throughout. Playback completion retires the sources through the HAL's
existing EOF path; an unbounded `motion_tracker` invocation keeps running after
that point. The bounded run's unavailable-sensor exit status is expected at EOF.
The validator accepts that termination only with the exact complete input count
and joined fusion summary. A premature EOF, missing input or continuity reset
fails. Intermediate output estimates can coalesce between reports. Keep
initialization, outage and recovered-navigation stack-monitor samples. The
existing 15% rejection floor and 20% warning threshold include the fusion worker
as well as both acquisition workers and the app owner.

```sh
python3 tests/nuttx-std/tracker-sim/fusion_playback.py \
  --metadata target/playback/covered-parking-urban-drive-gnss-outage-001.json \
  --receipt target/cores3-playback/resolved-profile.json \
  --log target/cores3-playback/ramlog.txt --target cores3 \
  --console target/cores3-playback/console.txt \
  --report target/cores3-playback/qualification.json
python3 -m unittest discover -s tests/nuttx-std/tracker-sim -p test_fusion_playback.py -v
python3 -m unittest discover -s tests/nuttx-std/tracker-sim -p test_stack_headroom.py -v
```

Use `--target nuttx-qemu` for an emulator capture or `--target host` for a native
host run; host mode does not require the NuttX console file. The check requires
advancing initialized poses from every configured estimator, usable solutions
before and after the recording's longest GNSS outage, advancing IMU poses during
the outage
while GNSS sequences pause, and final poses close to the recording's end. Health
may withhold selection during a long outage without stopping the nominal pose.
The startup IDs identify configured IMU devices, such as `onboard` and `imu`.
When two devices are configured, their shared clock and counts must agree. The
separate dataset identity is bound to the exporter metadata and the recording digest in the build receipt.
The result retains actual heap rows and task stack peaks. These are observations
from that run, not worst-case bounds.

CPU and restart qualification remain separate. Capture short scheduler-trace
windows during initialization, ordinary navigation, GNSS loss and recovery using
the existing tracing guide; verify coverage and loss before calculating worker
CPU time and idle margin. The diagnostic trace buffer and tasks consume memory,
so use a matched ordinary build for final throughput. The pinned
[scheduler configuration](https://github.com/apache/nuttx/blob/4268617f28ad0ed7e900a081ea1b33c9347458b3/sched/Kconfig)
warns that system-tick CPU sampling can alias timer-driven workloads; it is not
a substitute for those traces.
Repeat the existing warmup plus three joined restart/heap checks, including the
largest free block. If the selected target uses separate internal and PSRAM
heaps, retain both `Kmem` and `Umem`; a large external heap cannot establish
internal capacity. Physical CoreS3 startup, full replay, CPU and heap/stack
qualification are pending until an exact image has completed these checks.

### Pico 2 W recorded navigation

The `pico2w-tracker-playback` profile selects one IMU, GNSS and the existing
Pico radio configuration. Use the same 240-second outage window described
above. Its 692,028-byte recording fits in the 4 MiB flash. The production
Motion Tracker entry point and playback overlay run on the RP2350; the
physical sensor bus is outside this qualification.

```sh
cargo nxrs build --manifest-path app/motion-tracker/Cargo.toml \
  --profile pico2w-tracker-playback --features probe \
  --overlay target/tracker-fusion-input/outage.toml \
  --out target/pico2w-tracker
```

Back up and verify the board's full flash before installation. Start
`motion_tracker --interval-ms 200 --frames 1220` in NuttShell and use
`fusion_playback.py --target pico2w` with the same recording manifest,
profile receipt, deduplicated RAM-log lines and resource transcript.
The verifier checks the one configured estimator, including all 23,881
IMU samples and 364 GNSS fixes and the 59-second GNSS outage.

The first physical trial reached filter alignment with zero reported input
loss, then failed before the recording's outage. The navigation worker's
ARM prologue reserved 21,556 bytes for local storage, including temporaries
from the inlined filter replacement path. Isolating that operation reduces
the reservation to 4,436 bytes. The corrected target builds with the
Cortex-M33 hardware stack limit enabled. Complete physical playback and
radio export still require a passing run of this firmware.

### Cortex-M33 stack and navigation regression

The existing Pico CI job also runs the production navigation worker and
recorded IMU/GNSS HAL and service path on the MPS2 AN521 QEMU machine. The
fixture uses the same single-estimator release configuration and enforces a
520 KiB SRAM extent, a 60 KiB requested fusion stack, and the native ARMv8-M
hardware stack limit. The model lacks the optional FPU and uses software
floating point. Its scheduler occupancy describes the virtual CPU.

```sh
bash tests/nuttx-std/tracker-sim/cortex-m33/build.sh \
  target/tracker-fusion-input/outage.bin --out target/tracker-cortex-m33
python3 tests/nuttx-std/tracker-sim/cortex-m33/run.py \
  --image target/tracker-cortex-m33/nuttx/nuttx \
  --recording target/tracker-fusion-input/outage.bin \
  --metadata target/tracker-fusion-input/outage.json \
  --output target/tracker-cortex-m33/results
```

Ubuntu 24.04 CI uses QEMU 8.2. Its AN521 model has [reversed UART RX/TX interrupt wires](https://github.com/qemu/qemu/commit/5a558be93ad628e5bed6e0ee062870f49251725c).
When building for that emulator, add
`--overlay tests/profiles/mps2-an521-qemu8-uart.overlay.toml` to the build command.
The default profile uses the corrected board wiring.

The test checks all input counts and initialized navigation before, during and
after the 59-second outage, the existing stack headroom floor, and native
faults. Its diagnostic profile also requires zero native heap allocation and
reallocation requests from `imu-acquire`, `gnss-acquire` and `fusion-service`
from the first observation of both sources until one second before recorded
EOF. The final drain and source retirement requests are reported separately. A
native allocation followed immediately by release verifies the counter and
request hook before the window begins. The hook counts requests by calling
task before trace filtering, independent of trace-buffer capacity. The report
also records all native heap requests, including the test console and stack
monitor, which remain active during this window. This scope covers recorded
acquisition, alignment, fusion, GNSS outage and recovery on the target; actual
radio and display workloads retain their separate qualifications. The fixture
waits for both final recorded sequences to reach the estimator before causing
a terminal IMU failure. This checks filter replacement
and estimate retirement on the same worker stack. It measures guest idle and fusion task time at scheduler switches
using the monotonic timer, because the model's performance clock returned
zero. The corrected run completed all 24,245 inputs without reset or loss.
The fusion worker used 37,864 of 61,216 usable stack bytes, leaving 38.1%.
The IMU worker used 1,844 of 3,360 bytes and the GNSS worker used 1,788 of
5,920 bytes, leaving 45.1% and 69.8% respectively. Over the full window the
guest CPU was 13.23% busy, of which 11.38% was fusion. Its highest ten-second
occupancy was 20.41%. The original binary failed at
full filter initialization around 86 seconds into replay. The fault status
register was `0x00100000` (`STKOF`), and GDB identified the active covariance
conditioning call. The fix reduced the persistent worker frame from 21,556
to 4,444 bytes for the software-float build. Existing heap analysis and
ESP32-S3 replay checks did not exercise this ARM compilation and execution
path. The Cortex-M33 regression adds that runtime check to the existing Pico CI job.
Physical Pico qualification still requires the corrected hardware run.
