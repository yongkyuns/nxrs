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
  --profile cores3-main-radio-replay \
  --features probe --overlay /path/to/playback.toml \
  --target-c-source tests/nuttx-std/wifi/ffi/credentials.c \
  --out target/tracker-radio-replay
```

The replay defaults to 1,984 tracker frames. For a shorter manual fixture
run, `tracker_radio_replay 725 rapid-reconnects` keeps the same input timing
and reconnects at 20, 45 and 65 seconds.

A full pass requires three confirmed addressed reconnects during the replay,
both estimator lanes with zero input loss and continuity resets, and a complete,
sequence-contiguous phone recording spanning all three reconnects. CPU counters are sampled outside reconnect attempts. Heap snapshots are taken
before the tracker starts and after the radio and tracker have stopped, to avoid
introducing heap walks into the live pairing workload. The test owner uses a 16 KiB
stack and a bounded 16-event inbox. These are fixture resources.

## Use the iPhone without scanning

Install a signed Debug build of NxrsMonitor on the test iPhone. The existing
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
  --device "$TEST_IPHONE" --bundle "$TEST_BUNDLE" --seconds 360 --out target/phone-replay
```

The fixture's private pairing presentation callback emits the key only to the
test console. The automated runner extracts that line without retaining it.
The host checks the request identity and writes the final recording to
`phone.ndjson`. It verifies nonempty streams, zero reported misses and
interruptions, and consecutive sequences in the saved archive. A failed or
incomplete recording returns a nonzero status.
No key is stored in the result or included in a process argument. The iPhone
must be unlocked and have granted the Debug app Bluetooth access for the first
run.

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
