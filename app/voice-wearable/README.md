# Voice wearable

The same portable owner supports push-to-talk, voice memos and extended
recording for pendant and ring profiles. It opens a microphone only after an
explicit user action, an initial released button level, permitted power and
enough preserved storage to reserve an audio record and a terminal record.
The device composition must display Acquiring feedback before opening the
source. A feedback/input failure cancels capture.

A press held for 300 ms confirms the selected action. Short taps alone
never open the microphone or grant export. Hold after zero, one, two or
three taps for push-to-talk, memo, extended capture or history sync,
respectively. Select within 1.2 s of the last tap. Release stops push-to-talk;
memo, extended capture and sync remain active after release, and the next
press stops the selected operation. An expired or overrun tap selection
ignores the next hold until release. Input loss cancels the operation.
Gestures use observed button levels; a missing edge is never inferred.

The portable `runtime::run_devices` entry accepts the selected button and
microphone, the opened LED, provisioned History, and an authenticated peer
operation. It runs the same owner loop as the host fixture. There is one
shared twelve-event inbox, with up to 240 ms of PCM capacity (7.5 KiB of sample
storage) allocated during setup. Ten PCM blocks cover a 200 ms recording
operation and leave two slots for control in the representative load test.
Input overload disarms capture. Audio
overload ends the ordered session at its first rejected block. Control,
peer readiness and source blocks share this wait point. Startup and missing
source progress have 500 ms and 200 ms deadlines; peer progress combines its
transport and reply deadlines with this wait. The microphone and button
sessions are joined before releasing their callback endpoints, and previously
admitted microphone blocks are drained before sealing a completed clip. LED 0
shows that the microphone is acquiring or recording, through source retirement.
A failure to light it precludes opening the microphone. Ordinary rejected
start actions leave their typed error available to the owner.

The application owner receives ordered 20 ms PCM blocks from the bounded
task-context handoff. It uses the audio HAL's independent IMA codec and the
real recording service to stage up to 22 compressed blocks (3,608 bytes)
in caller-owned storage. A successful admission is only staged until the
history confirms the batch commit. Storage writes run outside the acquisition
callback. A separate terminal event records the stop reason, committed sample
count and first unavailable sample if known. Preserve retention stops capture
before consuming the terminal reservation. Cancel discards uncommitted staging;
previous durable records stay retained. Source and storage faults are distinct;
an uncertain storage mutation retains its attempted cursor instead of
claiming that the batch committed.

On the DK reference MX25R flash, sixteen page programs at the datasheet's
10 ms low-power maximum require up to 160 ms before bus and scheduling
costs. An unnecessary 240 ms sector erase would exceed the former 160 ms
inbox. The history now verifies the full unused sector and skips erase when
blank. A dirty sector still requires erase and can exceed the queue budget;
the source reports a terminal gap if admission fails. The larger bounded
inbox adds 2.5 KiB of PCM payload capacity without another worker. The
[MX25R datasheet](https://www.macronix.com/Lists/Datasheet/Attachments/8868/MX25R6435F,%20Wide%20Range,%2064Mb,%20v1.6.pdf)
defines those flash-only maxima; physical combined progress and peak memory
remain target qualification items.

Audio records use format 1/version 1, little-endian IMA blocks, and source
sample offsets. The terminal control record uses format 2/version 1 and a
separate stream (audio stream ID + 1). Its 17-byte payload is committed sample
count (u64 LE), first unavailable sample (u64 LE, all ones if unknown/absent),
and stop reason (u8). It represents one control event, not PCM. Audio stream
ID equals twice the first record cursor's ID in the provisioned history.

Only push-to-talk may admit live command audio, and only to the currently
authenticated generation. `ble::BleAssistant` owns the actual connectivity
`Pairing` and `Transfer` and checks that lifetime on every offer and reply. Give it the caller's
commissioned Pairing and pass it to `Voice::new`. The selected listener's
task-context wake calls `runtime::Events::peer_ready` so the application
owner progresses transport and capture from one wait point.
The first rejected or stale frame ends live delivery; the local clip continues.
An accepted finish requires a durable terminal record and normal capture
completion. The adapter retains the terminal sample count until the live
lane has completely flushed. That keeps Finish behind all admitted audio,
even when a partial history frame or control occupies the TLS stream. A live
expiry cancels the pending finish. Abort is best effort when the control and
live lanes are empty; if they are occupied, retiring the connection prevents
further partial command delivery. The peer must discard incomplete commands.
A reply is accepted only for the same connection generation and capture session before the
five-second timeout. Offline, replacement, pressure and timeout produce a
local pending result. There is no automatic upload or command retry.

### Voice control payload, version 1

The connectivity transfer carries these little-endian product controls inside
its authenticated TLS frames. Each has a 22-byte header: version `u8` (1),
kind `u8`, generation `u32`, capture session `u64`, and clip ID `u64`.

| Kind | Direction | Additional bytes |
| --- | --- | --- |
| 1 Begin | Device to peer | None |
| 2 Finish | Device to peer | Committed audio samples (`u64`) |
| 3 Abort | Device to peer | None |
| 4 Reply | Peer to device | Reply kind (`u8`: 1 note, 2 timer, 3 reminder), value (`u64`) |

The peer echoes the command's complete header identity in Reply. The owner
accepts a matching reply once, after Finish flushes and before its deadline.
A received frame already in progress before Finish flushes remains excluded
when its body is completed. The receiver can establish its own read/flush
order; the authenticated peer is responsible for sending replies after
processing Finish, including bytes that could remain entirely in transport
buffers before the receiver starts reading them.
The [iPhone companion](../../clients/ios/MOTION.md#voice-wearable-companion)
consumes this protocol using the existing phone BLE/TLS transport, runs local
Whistle/Needle inference, and validates the action before sending its reply.

### Committed history sync

A trusted local `Input::BeginSync` grants the currently authenticated peer
access to committed history while idle, armed and power-permitted. Requests
without that grant receive `Unavailable` before the owner reads flash.
`Input::EndSync`, cancellation, input or feedback failure, low power, recording
start and peer replacement revoke it. The grant belongs to that connection
lifetime, so a reconnect needs another explicit local action. A revoked
outstanding history frame retires the authenticated connection to prevent
further queued or partial export. The owner applies admitted local input and
sticky terminal actions before progressing transport. A completed history
transfer leaves the connection available for the next voice command.

The same storage owner reads and validates the exact committed cursor into its
idle audio batch buffer. One cached Record metadata entry permits contiguous
acknowledged chunks to reuse that validated payload. Starting recording
invalidates this cache before it uses the buffer. Stale cursors, incomplete or
corrupt records, wrong history and invalid offsets return their typed status.
History does not read flash during acquisition. Live audio uses the existing
Transfer source metadata and 164-byte IMA block without changing its frame format.

A positive transfer progress result schedules one more bounded turn. After
that, the owner waits on the listener readiness callback, product events or
protocol deadlines. Pairing uses its existing 15 ms active retry when a
handshake, a legacy transport or pending TLS/native work has no proven
readiness-only wait. A notifying, authenticated listener with a qualified
TLS input-wait observation uses the listener's retained retry and TLS
read deadline instead of the active retry. Physical notification, capture
and storage timing require target qualification.

```sh
cargo test --locked -p nxrs-voice-wearable
```

Host scenarios drive the real product owner with scripted local actions,
an independent assistant peer, a deterministic NOR partition, and actual
IMA and History implementations. They check exact compressed bytes and
record metadata, initial held-button rejection, duplicate input, release,
source failure, cancel, low battery, full storage, reply timeout and stale
peer rejection. The owner-loop scenario also checks that feedback is shown
before opening capture, an in-flight tail is committed after joining, the
matching peer reply is accepted and the button worker joins on startup failure.
An additional host qualification uses the pinned Mbed TLS provider and an
independent Python 3.13+ TLS-PSK peer over a loopback byte stream fragmented
into 20-byte writes. It stalls a partial history status before admitting
Begin, live audio and Finish, then checks wire order, exact PCM encoding,
terminal commit, rejection of a matching reply split across the Finish flush,
stale generation, session and clip replies, and actual retirement of queued
controls and audio on cancellation. The same peer checks a two-block local memo
byte-for-byte, saves a 196-byte prefix, reconnects, receives a denial until the
owner grants the new generation, and acknowledges the resumed suffix. Recording
revokes a pending archive before it sends. After renewing pairing, the test
replays 200 ordered blocks at a 10 ms delivery interval and independently
checks their encoded content, increasing timestamps and final 64,000-sample
commit. The Mac host completed this transfer and received its reply in 2.002 s
(16.38 kB/s of encoded audio, twice the nominal 8.2 kB/s source rate). This
uses real TLS over a fragmented loopback stream; physical BLE throughput
remains a separate measurement. The portable policy test verifies
unauthorized requests perform no flash reads and ACK chunks reuse the validated
batch buffer. The owner fixture also triggers a peer readiness callback during a
turn with an earlier coalesced wake and verifies progress before the fallback
deadline. A pending partially sent history frame also verifies that a local
end-sync or shutdown takes precedence over another transport turn.
Select the existing `macos-tls` or `linux-tls` fixture profile and set the
verified SDK archive and Python executable paths to repeat it.

```sh
NXRS_PLATFORM=macos-tls \
NXRS_TLS_ARCHIVE=/path/to/mbedtls-4.3.0.tar.bz2 \
NXRS_TEST_PYTHON=/path/to/python3.14 \
cargo test --locked -p nxrs-voice-wearable \
  authenticated_peer_orders_finish_after_live_and_rejects_stale_replies -- --ignored
```

The ordinary firmware command is `voice_wearable`. Profiles must supply
audio, button, LED, battery, dedicated raw recording flash and settings.
Provision the `voice.history-id` setting as an exact nonzero little-endian
64-bit history ID before starting the application. Missing or invalid IDs
fail before opening recording flash. Recovery opens existing history in
preserve mode without erasing or provisioning it. The entry reserves the
3,608-byte audio batch and one geometry-sized program scratch buffer.

The optional assistant uses the exact 32-byte `voice.assistant-key` in a
protected credential store. Its commissioned BLE lease lasts one hour.
Expiry retires all old transfer state. The deliberate sync gesture may
reopen an expired listener using the protected credential again; a failed
reopen remains idle until a new deliberate action. The peer must authenticate
again before a further explicit sync grant. No automatic reconnect grant or
command replay occurs. Unavailable transports, missing credentials at startup
and development-only plaintext custody leave the app offline; local button
recording remains available. No credential is embedded in firmware.

The owner reads the selected battery gauge at an explicit start or sync
action and every second during capture, reply wait or granted sync. External
power or a known state of charge of at least 10% admits work. Unknown or
failed readings deny it. There is no idle power polling or additional
worker. The host fixture verifies provisioned identity and custody, offline
capture, gesture admission, explicit lease reopen and power failure including
the active deadline. A NuttX SIM qualification uses the same ordinary
firmware entry with a file-backed microphone, native UINPUT button and USERLED
drivers, a register-level gauge with charged, depleted, charging and bus-error
states, and separate RAMMTD recording and settings regions. The independent runner reads each committed record from
flash and checks exact encoded block bytes and terminal sample counts.

```sh
python3 tests/nuttx-std/voice/sim.py --build-dir target/nuttx-sim-voice
```

The recording fixture executes each button gesture and capture interval with
one guest shell script. The exact recording and cadence checks therefore
measure guest behavior independently of host command round trips.

A fresh kernel runs the power-transition test. The modeled gauge reports
depletion on the next periodic refresh after charged admission. Guest
monotonic timestamps establish the refresh and retirement bound. The test
also checks no resumption while the button is held, new admission after
charging, denial on a failed gauge read and recovery after external power
returns. The recording oracle retains its separate storage budget.

Four repeated runs with 25–350 ms injected delays at host command
boundaries passed the exact recording and power checks. Extended capture
sustained 49.998–50.000 blocks/s in guest time.


Two AArch64 NuttX SIM runs verified three clips each from PTT, memo and
extended capture with consecutive sample offsets, exact IMA bytes and
committed terminal records. The extended clips contained 50,240 and 49,920
samples and sustained 49.745–49.751 blocks/s. The batch-start timestamps give
20,099.5–20,118.5 µs mean block intervals between adjacent committed batches.
The original 10 ms simulator scheduler tick rounded a 20 ms fake-audio
sleep to 30 ms (33.37 blocks/s). The shared audio fixture now selects the
native tickless 100 µs clock. The file-backed test driver paces each stream
against a monotonic deadline so ordinary scheduler delays do not accumulate
across blocks. This measures source block observation, before
encoding and commit. Physical PDM timing remains separate. The
[Renode Nordic qualification](../../tests/nuttx-std/renode/README.md#voice-recording-and-reboot)
runs the normal voice entry with native PDM, button, LED and TWIM plus modeled
raw storage. It verifies two committed recordings and history recovery across
modeled boots.

Native task stack high-water was 13,840 bytes for the voice owner, 1,824
for the button, 3,600 for microphone acquisition and 1,216 for the fake
audio driver. The two audio tasks disappeared after capture. Whole SIM heap
use was 1,570,800 bytes initially, 1,783,088 while recording and 1,852,360
at peak. After every clip it returned to 1,571,480 bytes (680 bytes above
initial use on first retirement). The larger inbox had added 2,688 bytes
in a matched 10 ms SIM link/run. SIM stack reservations include host padding.
The encrypted peer workflow is covered by the native host TLS fixture.

## nRF5340 DK reference build

Build the ordinary local voice recorder for the DK:

```sh
cargo nxrs build voice_wearable-nrf5340 \
  --out target/nrf5340-dk-voice-offline
```

This reference profile selects the board's first button and user LED, an
external compatible mono PDM microphone on A0 (P0.04 clock) and A1 (P0.05
rising-edge data), and an external nPM1300 on Arduino I2C (P1.02 SDA,
P1.03 SCL, address 0x6b). The PMIC must have valid external power input.
Its native status reports unknown battery presence and no state-of-charge
estimate. Battery-only capture requires a gauge reporting a valid charge.

The DK's MX25R6435F has 8 MiB of external NOR and 4 KiB erase sectors. The
first two sectors hold named NVS settings; the remaining 2,046 sectors are
available to recording through `/dev/mtdqspi0`. At full 22-block audio batches
and 20 ms per block, that permits at most about 15 minutes of accumulated
capture before terminal records and partial batches reduce capacity. Preserve
retention refuses capture when the terminal record cannot be reserved. The
board never mounts or force-formats this partition. Before first use, provision
a stable nonzero `voice.history-id` in settings and prepare the dedicated raw
recording storage explicitly; the application does not invent an identity or
erase existing recordings. Changing the partition layout requires migration.

The ordinary command cross-linked at `4ccff75c` with this profile, passing
all 142 native ABI and math checks after the OS capability and libc update.
The image was 204,960 bytes and linked static SRAM was 9,936 bytes
(including alignment). These figures exclude allocated stacks,
heap and runtime high-water; the entry stack reservation is 24 KiB. A native
model checks the actual board registration, independent partition geometry,
one-shot allocation and failure rollback. No physical DK run was performed.
The profile selects local recording without BLE or TLS. The
[connected-link comparison](../../tests/rtos-characterization/WEARABLE-RESULTS.md#connected-product-link-cost)
includes the native BLE/TLS and network-core controller image costs.
The explicit `nrf5340-dk-voice-connected` profile builds both core images for
[native BLE/TLS link qualification](../../tests/nuttx-std/nordic-rptun/README.md#nxrs-ble-host-link-test).
The default remains offline pending hardware startup and credential qualification.
Protected credential storage and a qualified entropy source remain gates
for authenticated sessions.
The existing authenticated peer test covers the portable protocol on the host.

Still to qualify on the reference hardware: provisioning, input/LED, PDM,
actual NOR operations and media latency, low-power operation, power-read
latency, queue priority/contention, stack high-water, allocation footprint and
capture deadlines. The twelve-event inbox uses no per-message allocation and
shares the existing messaging implementation.
