# Nxrs Motion for iPhone

Track a journey with the CoreS3 and your iPhone, record both IMUs and GNSS at
their full sensor rates, and share a recording for navigation analysis on your
computer. The standalone app uses the existing authenticated Bluetooth protocol
and requires no camera gateway enrollment.

The app requests the shared Protobuf sensor export when the tracker advertises
version 5, including full GNSS fixes. Existing firmware keeps its earlier
negotiated formats. The [telemetry schema and protocol](../../service/navigation-telemetry/README.md#protobuf-sensor-export)
are shared with the browser peer and generated from `sensor.proto`.

## Connect and record

1. Open `clients/ios/NxrsMotion.xcodeproj` and run the **NxrsMotion** scheme
   on an iPhone running iOS 16 or later. Select your signing team in Xcode.
2. Start the Motion Tracker firmware on the CoreS3 and tap **Pair** on its
   screen. In Nxrs Motion, tap **Pair**, then **Scan pairing code**. Allow
   camera and Bluetooth access. Entering the 64-digit key also works.
3. On **Live**, enable iPhone location if you want your phone on the map.
   Blue is the iPhone, teal the qualified fused tracker estimate, and orange
   the receiver's raw GNSS fix. The phone arrow uses its available true
   heading or course. The fused marker uses the qualified vehicle heading
   supplied by the navigation estimator. With older firmware, or when
   heading is unavailable, the marker uses the course inferred from recent
   positions. The raw GNSS marker also uses the inferred course. A dot
   indicates that direction is unavailable.
   Follow defaults to the fused tracker position, falling back to raw GNSS
   when the estimate is unavailable. Tap a source label to follow that marker,
   or toggle following to explore the map. A far-away iPhone location does
   not force the tracker map to zoom out. Negotiated compact position frames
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
resumes when foregrounded. Loss and interruptions remain explicit in the archive.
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
