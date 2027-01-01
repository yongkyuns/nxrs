# Motion Tracker radio coexistence on CoreS3

This fixture runs the ordinary Motion Tracker entry point while a second
test-only owner drives WPA2 association, DHCP and disconnect through the Wi-Fi
HAL. The test replays recorded IMU and GNSS samples at their original cadence
through the selected device bindings. It leaves display and BLE operation in
the application and uses an external phone as the export consumer.

The fixture starts from an addressed station and repeats disconnect and connect
after 65, 223 and 350 seconds. It reports command completion and link state
separately from the estimator input counts and continuity reports. The fixture retries unaccepted Busy admissions within the original
operation deadline and reports native operation failures separately. The same
controller owns all reconnects and is explicitly disconnected, stopped and
joined at shutdown. Credentials are supplied privately through the existing
Wi-Fi qualification input fixture.

Build with a CoreS3 qualification profile selecting the exclusive NuttX Wi-Fi
station HAL, both CPUs, BLE and display. Supply a timed playback overlay and
the existing credential input source:

```sh
cargo nxrs build \
  --manifest-path tests/nuttx-std/tracker-radio-replay/Cargo.toml \
  --target cores3_main_radio_replay \
  --features probe --overlay /path/to/playback.toml \
  --target-c-source tests/nuttx-std/wifi/ffi/credentials.c \
  --out target/tracker-radio-replay
```

The replay defaults to 1,984 tracker frames. For a shorter manual fixture
run, `tracker_radio_replay 725 rapid-reconnects` keeps the same input timing
and reconnects at 20, 45 and 65 seconds.

For a roughly 200-second recorded trial with startup arguments supplied by
the firmware, use `cores3-radio-rapid-replay` with a recording longer than
the trial. The duration leaves time for orderly shutdown before recorded
inputs end.
Its complete `[init]` table keeps `network = "on-acquire"` so the Wi-Fi HAL
brings the station up before association. A child profile's `[init]` table
replaces the parent's table, including the network initialization policy.

For cellular coexistence, use the `m5stack-cores3-stamp-catm` profile with an
attached modem and active SIM. Pass the normal tracker IP options after the
frame count and reconnect schedule, for example:

```text
tracker_radio_replay 1984 reconnects --cellular-apn APN --collector IPV4:PORT --collector-pin SHA256 --collector-report-secs 5
```

The fixture still owns Wi-Fi and the app owns PPP for its collector. Check
collector receipt while Wi-Fi is addressed and across all three reconnects.


A full pass requires three confirmed addressed reconnects during the replay,
both estimator lanes with zero input loss and continuity resets, and a complete,
sequence-contiguous phone recording spanning all three reconnects. CPU counters are sampled outside reconnect attempts. Heap snapshots are taken
before the tracker starts and after the radio and tracker have stopped, to avoid
introducing heap walks into the live pairing workload. The test owner uses a 16 KiB
stack and a bounded 16-event inbox. These are fixture resources.

## Physical SD recording and upload

Pass `persistent-reconnects` as the second fixture argument with the ordinary
tracker options `--collector IPv4:PORT --collector-pin SHA256 --collector-logs
--log-dir /mnt/sdcard/NXRSTEST --log-segment-kib 256`. Use a dedicated directory
on a mounted FAT card and a compatible acknowledged TLS collector. The fixture
drops Wi-Fi for 12 seconds at 45, 90 and 135 seconds. The automated iPhone
recording should span all three reconnects. A persistent run leaves the RAMLOG
reader with the storage owner, samples live heap and task stack peaks, and lists
the journal files after shutdown. Require contiguous archive and phone sample
sequences, durable receipts after each reconnect, bounded rotation and stable
heap usage. The 15% minimum stack headroom also applies to the native BLE
workers, controller, SDK timer and kernel work queues.

Use `300 persistent-restarts` to run four complete application lifetimes on
the same boot with the ordinary production diagnostics settings, with one 12-second Wi-Fi outage beginning at 20 seconds in
each lifetime. Reuse the same SD directory. Run the automated iPhone tool for
40 seconds per pairing key, with outputs in `phone-1` through `phone-4`. Keep
the fixture console in `serial.log` and check all four lifetimes with

```sh
python3 tests/nuttx-std/tracker-radio-replay/restarts.py /path/to/results
```

The restart check requires exact warmed PSRAM usage, bounded SRAM variation
within 256 bytes for native radio management allocations, stable largest free
blocks, loss-free phone recordings, and the existing stack headroom floor.
For allocation attribution, select `persistent-restarts-diagnostic` with
native `MM_BACKTRACE = 4`, `MM_BACKTRACE_DEFAULT = true`,
`MM_BACKTRACE_SEQNO = true` and `SCHED_BACKTRACE = true` in a qualification
profile. Keep the production RAMLOG size. It dumps allocations created after
each baseline through RAMLOG after the app has released its reader.


## Qualify shared ESP32-S3 startup and SPI master DMA

The optional native fixture forces CoreS3 board bring-up onto CPU 1 and
checks that the wireless interrupt registration restores its caller's affinity.
It opens and closes the common interrupt four times on CPU 1, including in
the PSRAM profile where the legacy flash-cache interrupt is otherwise unused.
Before starting playback, it connects the CoreS3 SPI2 MOSI pin to MISO through
the GPIO matrix with chip selects inactive, at 1 MHz. It checks data and guard bytes for
internal RAM, PSRAM, mixed, receive-only and in-place exchanges over different
word sizes, address alignments and descriptor boundaries. The fixture restores
the display wiring and releases its test buffers before normal tracker startup.

Use the same command above with this extra source and linker wrapping:

```sh
EXTRALINKCMDS='--wrap=board_late_initialize --wrap=nxrs_wifi_test_credentials' cargo nxrs build \
  --manifest-path tests/nuttx-std/tracker-radio-replay/Cargo.toml \
  --target cores3_main_radio_replay --features probe \
  --overlay /path/to/playback.toml \
  --target-c-source tests/nuttx-std/wifi/ffi/credentials.c \
  --target-c-source tests/nuttx-std/tracker-radio-replay/native/esp32s3-startup-spi.c \
  --out target/tracker-radio-spi-replay
```

The fixture must report CPU1 startup success and 160 passing SPI exchanges
before the full radio coexistence test. The shared SPI2/SPI3 master driver
uses one internal staging buffer per enabled bus with PSRAM, sized by the
existing `ESP32S3_SPI_DMA_BUFSIZE` (5,120 bytes on the CoreS3). It uses direct
DMA for suitable internal buffers and polling for unsuitable buffers when
PSRAM is disabled. The checked SPI interface returns DMA and descriptor
errors to callers, including the normal display and card drivers. A failed DMA
wait stops the engines before any staged receive data is copied. A hardware
command that does not complete within its wire-time deadline and a 50 ms
allowance, or a DMA engine that cannot be retired, triggers a retained fatal
error to protect shared bus ownership and caller memory.

In the current CoreS3 qualification, four boot runs passed the 160 exchanges
each. The 390-second recording delivered all 78,139 inputs with zero fusion
resets and three addressed WPA2 reconnects. The recording ended before the
1,984-frame app run and reported its terminal sensor fault. The separate
725-frame rapid-reconnect run passed another three reconnects, reported zero
input gaps and resets, and exited successfully. One earlier initial association
timed out. The automated iPhone harness below checks authenticated export and
recording continuity during the same reconnect sequence. A separate ESP32-S3 DevKit
build compiled both SPI masters and the legacy cache interrupt with one CPU
and PSRAM disabled. Only CoreS3 was tested on hardware.

## Physical peripheral failure recovery

Use the production sensor bindings without a playback overlay. Add the
`native/cores3-peripheral-faults.c` and `../tracker-sim/display_fault.c` sources
to the SPI startup fixture and add `--wrap=ft5x06_register --wrap=spi_transfer`
to the existing `EXTRALINKCMDS`. Build using
`cores3_radio_rapid_replay` for three Wi-Fi reconnects and a 200-second run.
The fixture checks a real I²C NACK followed by a successful PMIC read. A
fixture-only touch bus adapter then returns one isolated error and four
consecutive errors to the production touchscreen driver. All other I²C
operations continue on the physical controller. Require `NXRS_NATIVE_I2C PASS`,
read recovery at 5 and 504, exactly one sustained touch failure and recovery
report, 160 passing SPI exchanges, and zero phone export misses through all
three reconnects. The display fixture also rejects one strip and checks for
`motion-tracker display recovered` after a complete redraw. The phone harness described below requires no pairing scan.

## Use the iPhone without scanning

Install a signed Debug build of NxrsMotion on the test iPhone. The existing
Debug-only `--tracker-qualification` entry starts the normal tracker
connection and recording owners from a one-use request in the app container.
The Release application does not include this entry.

Pipe the temporary 64-digit pairing key from the test console directly to the
USB controller. The controller copies a private request, activates the app,
starts recording as soon as export data arrives, and retrieves the terminal
status and recording.

```sh
# The input stream must supply just the key, with no console logging.
private_pairing_input | python3 tests/nuttx-std/tracker-radio-replay/iphone.py \
  --device "$TEST_IPHONE" --bundle "$TEST_BUNDLE" --seconds 360 --minimum-imu-hz 95 --out target/phone-replay
```

The fixture's private pairing presentation callback emits the key only to the
test console. The automated runner extracts that line without retaining it.
The host checks the request identity and writes the final recording to
`phone.ndjson`. It verifies nonempty streams, zero reported misses and
interruptions, and consecutive sequences in the saved archive. For a 100 Hz replay, the example
also enforces at least 95 received samples per wall-clock second for each IMU.
A failed or
incomplete recording returns a nonzero status.
No key is stored in the result or included in a process argument. The iPhone
must be unlocked and have granted the Debug app Bluetooth access for the first
run.

The same driver can upload a signed tracker image over BLE, wait for the
confirmed image version and then record live sensor export. Use
`--firmware /path/to/nuttx.signed.bin`; add `--cancel-firmware-at 0.02` to cancel
at 2% and verify export resumes. Both operations use the production phone
connection and firmware sender. The FOTA profile and initial USB bootloader
installation are described in [firmware updates](../../../docs/firmware-updates.md).
Keep the USB console connected through the trial and confirmed boot.

## Physical BLE progress recovery

Use the production sensors, Wi-Fi and display with the radio replay profile.
Add `native/ble-progress-fault.c` as a target C source and
`--wrap=bt_stop_advertising --wrap=bt_att_try_notify` to
`EXTRALINKCMDS`. The wrapper leaves the first tracker lifetime untouched.
On the second lifetime it returns temporary ATT admission failures for five
seconds starting 15 seconds after the first notification, then for 50 seconds
starting at 45 seconds. Both faults run in the existing notification owner.

Build with `--target cores3_ble_progress_recovery`. This qualification
profile starts two complete tracker lifetimes on one boot. Use a 100-second automated
iPhone recording for the first lifetime, then a 105-second recording with
the iPhone harness's `--expect-recovery` option for the second.
The first recording must be complete at full rate through three addressed
Wi-Fi reconnects. The second must contain two contiguous sensor segments,
a reconnect and resume marker between them, and an incomplete end with
reason `disconnected` after the prolonged stall. The phone harness checks
the saved archive independently. Check the firmware's timed-out notification
markers, capture high-water, and communications stack peaks. No fault wrapper
is included in the production image.

## Controller receive-credit experiment

The ESP32-S3 controller asserted during GATT discovery when it interpreted
Host Number Of Completed Packets (HCI opcode `0x0c35`) as an ACL header.
The native VHCI driver now retains a single transmit permit until the
controller completion callback, including across HCI command and ACL
workers. This uses the existing mutex and semaphore and leaves receive
credits enabled for production. To isolate this
from streaming bandwidth, add the fixture's `controller-credit-isolation.toml`
with `--overlay`. The NuttX host then omits controller receive-credit commands.
This is a diagnostic configuration pending qualification of receive-queue
overload and callback progress. Product profiles retain normal flow control.

The peripheral requests a 15 ms interval once the phone subscribes to
streaming notifications. With `probe`, the provider reports the initial
and negotiated interval and the transmit-window counters. The phone can
choose a different interval. Record the observed interval and the actual
received sample rates before accepting a throughput result.

## Controller transmit data length

The HCI ACL buffer size and the over-the-air link-layer packet length are
separate limits. A controller advertising 251-byte ACL buffers can still
transmit 27-byte link-layer packets, which fragments large notifications and
reduces the radio time available for useful data. During HCI initialization,
the NuttX host now suggests a data length of up to 251 bytes to controllers
that support Data Length Extension. The requested transmit time is bounded
by the airtime of the same payload on the 1 Mbps PHY. The controller and
peer negotiate the effective parameters. A rejected optional command is
reported once and the existing compatible link remains available.

To inspect the negotiated length on the CoreS3, add
`--target-c-source tests/nuttx-std/tracker-radio-replay/native/hci-data-length.c`
and `EXTRALINKCMDS='--wrap=bt_receive'` to the normal physical replay build.
The fixture reports `NXRS_HCI_DATA_LENGTH` events with the transmit and receive
lengths and times. Require `tx=251 rx=251` with the qualified iPhone, and check
that the complete phone recording spans all reconnects. The ordinary BLE
pressure probe still reports the bounded HCI credits and pending packets.
Signal loss can stop controller packet completions even when these counts
are correct. Record the signal strength and disconnect cause when qualifying
weak links, and distinguish this condition from host credit accounting.

## Qualify ESP32-S3 SMP RNG pacing

Build the normal CoreS3 radio fixture with the existing private Wi-Fi input
and add `native/rng-burst.c` as a target C source. Set
`EXTRALINKCMDS='--wrap=bt_start_advertising'`. The fixture checks RF entropy
admission and runs the native sampler before the first BLE advertisement.
It pins two tasks to different CPUs and measures dense same-core pairs,
512 alternating requests per core, and 2,048 concurrent requests per core.
The output contains only timing and counts. The independent shared timer
checks aggregate minimum spacing, while the local cycle counter checks
closely spaced calls. Timer observation tolerances are recorded in the test.
Require two passing `RNG_BURST core=` records and one aggregate `RNG_BURST`
PASS, then use the normal full-rate BLE recording check through all three
Wi-Fi reconnects. The test does not measure entropy quality or establish an
absolute interrupt latency bound.
