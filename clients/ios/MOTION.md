# Nxrs Motion for iPhone

Track a journey with the CoreS3 and your iPhone, record both IMUs and GNSS at
their full sensor rates, and share a recording for navigation analysis on your
computer. The standalone app uses the existing authenticated Bluetooth protocol
and requires no camera gateway enrollment.

The app requests the shared Protobuf sensor export when the tracker advertises
version 5, including full GNSS fixes. Existing firmware keeps its earlier
negotiated formats. The [telemetry schema and protocol](../../service/navigation/README.md#protobuf-sensor-export)
are shared with the browser peer and generated from `sensor.proto`.

## Connect and record

1. Open `clients/ios/NxrsMotion.xcodeproj` and run the **NxrsMotion** scheme
   on an iPhone running iOS 16 or later. Select your signing team in Xcode.
2. Start the Motion Tracker firmware on the CoreS3 and tap **Pair** on its
   screen. In Nxrs Motion, tap **Pair**, then **Scan pairing code**. Allow
   camera and Bluetooth access. Entering the 64-digit key also works.
3. On **Live**, enable iPhone location if you want your phone on the map.
   Blue is the iPhone, green the qualified fused tracker estimate, and orange
   the receiver's raw GNSS fix. The phone arrow uses its available true
   heading or course. The fused marker uses the qualified vehicle heading
   supplied by the navigation estimator. With older firmware, or when
   heading is unavailable, the marker uses the course inferred from recent
   positions. The raw GNSS marker also uses the inferred course. A dot
   indicates that direction is unavailable.
   Follow uses the iPhone position first, then the fused tracker estimate,
   then raw GNSS, depending on which sources are visible and have a fix.
   The map rotates so the followed marker points up. When its direction is
   unavailable, the map faces north.
   Tap a source in the legend to hide or show its marker and route. Toggle
   following to explore the map freely. Negotiated compact position frames
   update the live marker and recording independently of the 1 Hz dashboard.
4. Tap **Start recording** when full-rate export is live. The screen stays
   awake while connected. Check the received and missed counters and expand
   **Live graphs** to inspect acceleration and angular velocity.
5. Tap **Stop recording**. Open **Recordings** to browse, scrub or play back
   the route and inspect raw IMU windows. Share the original NDJSON file to
   your Mac via AirDrop, Files or another system sharing destination.

A successful pairing saves the key and peripheral identifier in the iPhone's
device-only Keychain. Reopening the app reconnects automatically while the
firmware still accepts that key. Each BLE transport lease lasts one hour.
When the tracker uses an admitted persistent credential provider, it prepares
its pairing key before acquisition and reuses it on restart. The QR code
appears only when first requested or when the local Pair control is opened.
After a lease expires, the tracker
advertises again with its saved key. Temporary pairing remains available
on profiles without a credential provider.

The phone retries radio loss with a backoff of up to 30 seconds and can
authenticate the saved key if the tracker advertises with a different
CoreBluetooth identifier. Keep the app open during capture. To remove only the
phone's saved key, open **Device → Forget tracker**. To revoke the tracker's
persistent key, stop the tracker and run `motion_tracker --forget-pairing`
before starting it again. The next setup generates a fresh key.

The development CoreS3 profile explicitly permits unencrypted named settings.
The default profile requires protected credential custody, which is not yet
qualified on NuttX. See the [credential policy](../../docs/security.md).

Backgrounding pauses Bluetooth and marks a recording interrupted. The phone
resumes when foregrounded. While the app is active, a lost or stalled stream
triggers automatic reconnection. If sensor samples do not resume within 30
seconds of the interruption, the phone saves the existing recording as
incomplete and continues trying to reconnect. Loss and interruptions remain
explicit in the archive.
A recording with no valid position fixes can still contain the complete IMU
streams.

## Use the phone's network

The Device tab supports two independent endpoints.

- **GNSS assistance relay** forwards the firmware's existing authenticated
  byte tunnel to the configured IPv4 address and port. Start the tracker
  with `--aiding-via-phone --time-relay IPV4:PORT --time-pin SHA256 --aiding live`.
  Enter that same endpoint on the phone. The tracker validates its relay pin.
  Map tiles can also be downloaded through the paired phone.
- **Gateway collector** sends current tracker summaries over the phone's IP
  connection with TLS 1.3 and the configured SHA-256 certificate fingerprint.
  Enter the collector IPv4 address, port, fingerprint and report interval.
  Reconnect to apply the settings. This uses the same v1 summary schema as the
  firmware's direct collector. Its network work runs independently from BLE,
  with one pending summary task and one in-flight send. Raw recordings stay
  local. A tracker-only cellular subscription is unnecessary.

See [the firmware guide](../../app/motion-tracker/README.md#live-iphone-data-over-bluetooth)
for device setup, pairing and transport limits.

## Recording format and migration

The existing `nxrs-motion-tracker` v1 NDJSON header, sensor rows, source
sequences, common monotonic/UTC timestamps and completion footer are retained.
Optional `position` rows contain the qualified navigation estimate and its
original microsecond timestamp, including the optional heading in degrees
clockwise from north. Sensor writing remains on the bounded writer
queue independently of rendering or telephone network progress. Playback scans
files off the UI thread, indexes raw IMU ranges and bounds retained map points.

Share existing tracker files from Nxrs Home Settings, save them to Files, then
tap **Import archive** in Nxrs Motion Recordings. iOS isolates the two apps'
local storage. The new app imports the original file without modifying its
measurements. [Run a recording through the NuttX sensor replay](../../tests/nuttx-std/tracker-sim/README.md#replay-an-iphone-recording)
for deterministic processing on the computer.

## Build and test

```sh
cd clients/ios
swift test --jobs 2 -Xswiftc -warnings-as-errors
xcodebuild -project NxrsMotion.xcodeproj -scheme NxrsMotion \
  -destination 'platform=iOS Simulator,id=YOUR_SIMULATOR_ID' \
  CODE_SIGNING_ALLOWED=YES CODE_SIGN_IDENTITY=- test
```

The simulator exercises the production parser, full-rate reception, loss
accounting, notification reassembly, saved pairing, map and archive playback.
The UI test navigates the live graphs, device settings, recording library and
playback using a labeled preview archive. A Mac loopback test verified a
real TLS 1.3 P-256 collector with matching and incorrect fingerprints. Physical
Bluetooth pairing, sustained recording, heading and live network collector
delivery require qualification on a real iPhone with the CoreS3.

### Replay a recorded CoreS3 stream

The Debug simulator can also receive measurements from a finalized tracker
archive. The replay tool reconstructs timed v3 sensor frames and dashboard
messages, preserving source sequences, timestamps and sensor values. An
optional matching CoreS3 console log supplies its recorded fused positions
when the older phone archive contains only raw sensor rows.

```sh
python3 clients/ios/ci/replay_tracker.py phone.ndjson \
  --fusion-log console.log --output /tmp/tracker-replay.bin
```

Build and install Nxrs Motion in the simulator. Copy `tracker-replay.bin` into
the app's `Documents` directory and launch the app with
`--motion-recorded-replay`. The normal receiver, recorder, live map and
recordings library process the input at its original timing. Add
`--motion-replay-accelerated` to run at four times the recorded rate. The
recording is saved automatically under `Documents/Replay Results/` in an
isolated simulator library. This tests the app above the BLE/TLS transport.

```sh
python3 clients/ios/ci/replay_tracker.py phone.ndjson \
  --fusion-log console.log --verify-archive /path/to/replayed.ndjson
```

The comparison checks every sample's binary value, sequence and timestamp,
the fused position rows and the archive completion marker. The local UI
regression `testRecordedCoreS3StreamAndPlayback` uses the December 18
six-minute CoreS3 capture (35,824 samples per IMU, 466 GNSS fixes and a
127.5-second fix outage). Grant simulator location access and start a
simulated location route before running it. The capture and logs remain
private local test inputs.

## IMU die temperature

When supported by the connected firmware, Motion Tracker recordings include separate `temperature` rows for each IMU at approximately 1 Hz. The rows carry the sensor name, independent sequence, monotonic `timestamp_us` and `received_ms`, available `utc_ms`, and `temperature_c` in Celsius. A failed read is recorded with `temperature_status:unavailable`; sequence gaps or failed reads make the recording incomplete. Existing archives still open.

## Voice wearable companion

A model-enabled build adds a **Voice** tab. Connect with the commissioned
64-hex-digit `voice.assistant-key`, then hold the wearable's record button
and release it to submit a command. The phone uses the same authenticated BLE
transport as Motion Tracker, with the
[voice control and audio protocol](../../app/voice-wearable/README.md#voice-control-payload-version-1).
English commands can save a note, save an unscheduled local reminder or start
a timer (first enable timer notifications). The transcript and saved entries
are visible in the app. Incomplete clips, unsupported requests and inference
failures leave the wearable's local recording available.

The phone validates ordered 16 kHz IMA ADPCM blocks and retains at most 30
seconds of decoded audio per clip (1.83 MiB of samples, at most two clips
during overlap). Stalled captures expire after two seconds without data. It prepares Whistle and Needle
3 when connecting, runs inference on one serial worker with two native
compute threads, and validates the structured action before execution.
The response uses the original command identity and must be admitted within
four seconds of Finish. Disconnect and Abort invalidate outstanding results.
The worker keeps the models loaded for subsequent recordings. The firmware
and its acquisition path are unchanged.

### Build with local models

The pinned Cactus 4.2.2 ARM64 archives declare iOS 27.2 in their build
metadata. The native library also links against iOS 27.0 and ran the actual
models on an iPhone 14 Pro with iOS 27.0.1. The voice build therefore targets
iOS 27.0 and retains the linker warning about the newer vendor archive.
The ordinary iOS 16+ app build and CI can run without downloading the model
package.

```sh
python3 clients/ios/ci/prepare_voice.py target/phone-voice
xcodebuild -project clients/ios/NxrsMotion.xcodeproj -scheme NxrsMotion \
  -xcconfig "$PWD/target/phone-voice/Voice.xcconfig" \
  -destination 'generic/platform=iOS' build
```

Select your signing team as for the standard app. The setup verifies the
runtime and weights against pinned SHA-256 hashes and bundles them for offline
use. Whistle and Needle 3 together occupy 52.3 MB, plus the 2.3 MB static
runtime archive before linking. The runtime has a native C ABI for other
mobile platforms. The current companion and action execution are Swift for
iOS. The Android monitoring app has no wearable companion yet.

### Model comparison

The matched Apple M6 Mac run used two threads for Whistle and for the
Sherpa-ONNX Parakeet TDT 0.6B v3 INT8 recognizer, followed by the same Needle
3 model and production action validator. Thirty synthetic commands (ten
commands each in Samantha, Alex and Daniel voices) and ten English US
[MINDS-14](https://huggingface.co/datasets/PolyAI/minds14) recorded utterances
outside the supported action set were tested. Times include recognition and
tool inference after the complete audio is available, excluding transport and
phone action execution. Process peak memory
includes the model/runtime overhead and the benchmark process.

| Metric | Whistle + Needle | Parakeet + Needle |
| --- | ---: | ---: |
| Correct supported actions or refusals | 27/30 | 30/30 |
| Correct refusals on recorded utterances | 10/10 | 10/10 |
| Command median | 40 ms | 110 ms |
| Command p95 | 68 ms | 138 ms |
| Recorded speech word error rate | 10.6% | 8.8% |
| Peak process memory | 190 MiB | 1,084 MiB |

Whistle is the compact candidate for the first companion build. Parakeet
recognized all the synthetic commands correctly; three failed Whistle
commands came from the Daniel voice. More real wearable speech is needed
to establish recognition quality. The simulator also ran the actual linked
Whistle/Needle provider on a timer recording twice and on silence (0.23–2.84 s
cold, 0.04–0.72 s warm for the spoken command, using the local iOS 27.0 simulator
with a qualification-only deployment override). The iPhone qualification
below exercises the same native library on iOS 27.0.1.

### Locked-phone response timing

With an active voice connection, the iPhone continues to receive subscribed
BLE notifications while locked using the CoreBluetooth central background
mode. Motion Tracker continues to pause its own recording on backgrounding.
Explicit Disconnect retires the voice connection. The background session
qualification assumes the app has been opened after unlocking the phone.

An iPhone 14 Pro (iOS 27.0.1) connected to an independent Mac BLE
peripheral using the firmware's 16 kHz ADPCM codec, the notification/ACK
transport and TLS 1.2 PSK. The Mac paced a recorded note command at 50
blocks/s and timed Finish to its matching authenticated reply. The
physical phone ran recognition and saved the note.

| Phone state | Successful replies | Median | Range |
| --- | ---: | ---: | ---: |
| Foreground | 5/5 | 176 ms | 174–240 ms |
| Locked, active session | 5/5 | 807 ms | 717–830 ms |
| Locked, reconnected session | 5/5 | 801 ms | 784–807 ms |

After two idle intervals longer than a minute, the first attempted command
encountered a closed connection. The phone reauthenticated while locked;
the five reconnected measurements above succeeded. First-command delivery
after extended idle remains a qualification gate
([#764](https://github.com/yongkyuns/nxrs/issues/764)). The wearable hardware
itself was emulated on the Mac.

Repeat with the [Mac BLE fixture](ci/voice_locked_peer.py) (Python 3.13+,
Swift, Rust). It generates a one-use lab key and an ADPCM command using
the production codec. Use a model-enabled Debug build installed on a paired
iPhone. Copy the lab key into the app container and launch the test screen.

```sh
python3.13 clients/ios/ci/voice_locked_peer.py target/voice-locked
# In another terminal:
xcrun devicectl device copy to --device "$IPHONE" \
  --domain-type appDataContainer --domain-identifier org.nxrs.motion \
  --source target/voice-locked/voice-qualification-key \
  --destination Documents/voice-qualification-key
xcrun devicectl device process launch --device "$IPHONE" \
  --terminate-existing org.nxrs.motion --voice-qualification
```

Enter `foreground 5` in the Mac fixture after TLS authentication, then lock
the phone and enter `locked 5`. Repeat after at least a minute of idle.
Check the device's lock state using `devicectl device info lockState`.
The qualification screen uses a separate note store. Connection transitions
and recovery reasons are available in `Documents/voice-qualification-status.txt`.


Repeat the Mac comparison using
[voice_benchmark.py](ci/voice_benchmark.py) and
[Sherpa-ONNX's pinned model variant](https://k2-fsa.github.io/sherpa/onnx/pretrained_models/offline-transducer/nemo-transducer-models.html).
Install NumPy and Sherpa-ONNX 2.0.4 in a local Python environment, extract the
Parakeet v3 INT8 archive, and run both modes in the same scratch directory.

```sh
python clients/ios/ci/voice_benchmark.py whistle target/voice-benchmark
python clients/ios/ci/voice_benchmark.py parakeet target/voice-benchmark \
  --parakeet /path/to/sherpa-onnx-nemo-parakeet-tdt-0.6b-v3-int8
```

For recorded speech, pass the same `--recorded` JSON array of
`[16 kHz mono WAV path, transcript]` pairs to each command. The comparison
used MINDS-14 en-US train rows 0, 4, 8, 12, 16, 20, 24, 28, 32 and 36
resampled to 16 kHz. These recordings are outside the supported action set;
the benchmark expects no action from them.
