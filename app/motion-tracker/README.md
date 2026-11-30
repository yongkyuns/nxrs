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

The runtime composes acquisition, screen and communications. The `screen`
module owns gestures, the pairing view, chart history and map presentation,
including projection, viewport selection and the display tile cache. The
`communications` module owns BLE and collector delivery, tile requests and
reply decoding, and the snapshot format used by BLE, TLS and USB diagnostics.

## Dashboard

The CoreS3 opens on the graph. Swipe down to show **IMU 1**, **IMU 2**,
**GNSS** and the pairing control in one row. Select a view, swipe up, or tap
outside the row to hide it.

Each IMU tab plots the three axes of **Accel** or **Gyro** for the last
12 seconds, sampled for display at up to 5 Hz. Readings use the sensor's
own coordinate frame. **GNSS** plots up to 96 recent fixes on an offline,
north-up grid with a distance scale, current coordinates and ground speed.
Loss of fix breaks the trail. This view works without internet access.
The GNSS view overlays a street map when a tile is available.

The dashboard samples the latest observation from each sensor when it redraws
or publishes telemetry. Touch events and sensor faults have their own inbox.
The BLE export receives the full stream before the dashboard downsamples it.
The tracker expires IMU readings after 500 ms and GNSS fixes after three
seconds. These display freshness limits do not stop acquisition. An explicit
GNSS no-fix report marks the position stale immediately; the next valid fix
restores it.

## GNSS street map

Open **GNSS** with a live fix. When a source is available, the screen shows
an OpenStreetMap view with the current position and recent trail. The
offline route plot remains available during fix loss, tile loading, and
network outages.

The tracker starts at zoom 18. Use `--map-zoom 17`, `--map-zoom 16`, or
`--map-zoom 15` for a wider view. Each step up halves the width and
height of geographic coverage. Higher zooms use the same bytes per tile
and can cross more tile boundaries while moving.
The viewport centers on the current GNSS fix even when the tracker is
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
stores each row losslessly in small blocks to limit heap pressure during
sensor export. The tracker downloads one tile at a time and can start
the next visible tile as soon as the previous one succeeds. Replacing a
request still observes the five-second interval. Tile arrival wakes the
display for a redraw.
Direct IP dialing uses a temporary 8 KiB stack and opens a
separate TLS session for the reply. The phone or relay fetches the PNG
over HTTPS and uses HTTP caching. It lightly sharpens the raster after
resizing to preserve thin labels in the 16-color palette. Tile coordinates
reveal the approximate area of the fix to the tile source. Downloads are
limited to the open GNSS viewport.

[OpenStreetMap tile usage policy](https://operations.osmfoundation.org/policies/tiles/)

### Bluetooth through the phone

Pair in the updated Nxrs Home app and leave Motion Tracker open on the
phone. It uses its internet connection to fetch the visible tile and
returns it over the existing authenticated BLE/TLS connection. The iPhone
can use Wi-Fi or mobile data. Older companion clients can continue to read
telemetry from the tracker.

### Direct Wi-Fi

For operation without a phone, run the pinned IPv4 relay on a private,
unmetered Wi-Fi network. The tracker uses the OS default route. A
cellular-capable profile rejects direct map relay configuration because that
route could use PPP. The stock CoreS3 profile leaves Wi-Fi disabled. Use
the paired phone for maps on the Stamp profile.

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

On a cellular profile, supply the APN as well. The time source waits for the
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
a map fallback, and direct map requests remain disabled on cellular profiles.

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

The source shares the existing relay request slot and temporary 8 KiB TCP-dial
stack. Enabling it on a cellular profile makes that stack and one additional
socket/TLS context reachable alongside BLE and the collector. It adds no permanent
worker or per-source queue. The stack reservation does not include the TLS heap,
kernel socket buffers or task bookkeeping. The request and reply carry 30 bytes
in total; carrier traffic also includes TLS, TCP and PPP overhead, so this is an
attempt limit rather than a byte quota.

The stock CoreS3 profile still leaves Wi-Fi disabled. A phone source needs explicit framing and a supported
clock-quality contract; it cannot infer accuracy from the phone's wall clock.
Other position/time sources remain tracked in [#491](https://github.com/yongkyuns/nxrs/issues/491).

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

Add `--cellular-apn YOUR_APN` on a cellular profile. The aiding endpoint options
are aliases for `--time-relay` and `--time-pin`; there is one endpoint and one
shared relay request slot. A configured map relay is also an endpoint fallback
on profiles where direct map access is available. No provider credential or
provider URL belongs in the device command. Configure the
[relay's source adapter](../../tools/tracker-map/README.md) separately.

`live` downloads current assistance and injects it immediately. `predicted`
downloads assistance for future days; its default requested horizon is seven
days. The generic request accepts 1–255 days, while each provider can support a
smaller set. The first provider supports 1, 3, 7 and 14 days. An unsupported
request returns unavailable instead of silently choosing another horizon.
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
requests a fresh, small `NXT1` time sample and submits that time with the cached
bytes. If the receiver rejects them as stale or inapplicable, the next bounded
attempt downloads new data. The driver selects the current predicted epoch;
stored initialization timestamps are never replayed. The reusable cache and HAL
APIs also accept a caller's qualified local or phone time, so cached injection
itself has no network dependency. This app currently obtains that time from the
pinned relay; its telemetry clock and an unqualified RTC counter are not trusted
as an external time source.

The reusable APIs are `navigation::aiding::ArtifactRequest`,
`ArtifactDownload`, `DownloadedArtifact`, `ArtifactCache` and
`gnss::aiding::AidingHandle::try_submit_artifact`. The downloader steps a
caller-authenticated `Read + Write` stream; it does not open a socket or own a
worker. Each poll performs at most one transport operation and reads at most
1024 body bytes. Applications can use another source by supplying a compatible
complete `Artifact` and a fresh `TimeAid` to the same HAL API.

The wire envelope is versioned as `NXA1` and checks the echoed format, product
and body length before allocating. The reusable APIs admit at most the lesser
of the receiver's advertised bound and 64 KiB. Motion Tracker further shares
a fixed 64 KiB data-storage budget between one artifact and the 512-sample BLE
export queue. Its download and cache limit subtracts the queue's actual sample
storage from that budget, even before BLE connects. A 40-byte capture sample
leaves 44 KiB for an artifact. The bound stays fixed through cache reuse, Busy
admission and receiver injection. Export continues to allocate its queue when
requested. Allocator metadata, TLS/network state and filesystem
storage or buffering for the optional cache are additional memory costs.

An older cache or source response above the app's bound is rejected; the app
does not truncate data or reduce the requested prediction horizon. One payload
allocation moves from the download or cache to the receiver owner; Busy admission
returns it unchanged. There is no payload queue, second full-size copy, new
permanent worker or new dial stack. The previous aiding completion must be
consumed before another submission.

Orbit acquisition has a 45-second deadline, distinct from the 12-second
time-only exchange. Cellular use permits at most two started source dials per
GNSS session, each within the app's advertised body limit. TLS and network
overhead are additional. Incomplete downloads are discarded on link generation
change, timeout or cancellation. Complete downloads already awaiting admission
and admitted GNSS work retain their original lifetimes. Receiver UTC does not
retire orbit assistance. Failed aiding leaves normal navigation running.

The first receiver implementation is the
[M9 GPS MGA1 adapter](../../driver/ubx/README.md). It validates the complete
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
| GNSS | M135 NEO-M9N at 38,400 baud, with the module TX on M5-Bus pin 15 and RX on pin 16 |
| Display | Built-in ILI9342C panel on SPI2 |
| Touch | Built-in FT6336 on internal I²C at `0x38` |

Attach the M135 antenna for an outdoor fix. The CoreS3 display binding targets
the ILI9342C. M5Stack's August 2026 revision uses ILI9342E and needs separate
qualification. See the [CoreS3 pin map and revision
history](https://docs.m5stack.com/en/core/CoreS3) and the
[M135 switch and pin map](https://docs.m5stack.com/en/module/Module_GNSS).

The `m5stack-cores3-dual-imu` profile uses internal RAM. Enabling octal PSRAM
stalled the tested CoreS3 during startup. The profile reserves 16 KiB at flash offset
`0xf00000` for NuttX named settings. Use a dedicated firmware layout with that
region available. The app stores its versioned report interval under
`motion.interval`. The default is 200 ms and an explicit update accepts
100–2000 ms. Settings contain no location history or credential material.

```sh
python3 upstream/mbedtls/fetch.py
cargo nxrs build --app motion-tracker --profile m5stack-cores3-dual-imu
```

Use `set RUST_BACKTRACE full` in NSH to print raw Rust panic addresses on
CoreS3. Keep the matching `nuttx/nuttx` ELF from each deployed build for
offline symbolization with `xtensa-esp32s3-elf-addr2line -f -C -e nuttx/nuttx <address>`.

After loading the firmware on the matching board, run at the NuttX console:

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

`motion_tracker --battery` prints one AXP2101 reading and exits. It reports
the estimated charge percentage, the direction of charge and whether
external power is available. A missing pack or unavailable estimate has
its own status. The command can be run from the NuttX shell before starting
the live dashboard.

## Live iPhone data over Bluetooth

1. Run `motion_tracker`, swipe down and tap **Pair**. **Cancel** closes the QR
   panel and ends that pairing attempt. The `--ble` option opens the same panel
   at startup.
2. Open **Motion Tracker** from Nxrs Home Settings or the setup screen.
   Tap **Scan pairing code** and point the iPhone at the CoreS3. Allow camera
   and Bluetooth access when prompted.
3. The app shows both accelerometers, GNSS status, and location when a fix is
   fresh. It clears stale readings and reconnects to the paired tracker after a
   temporary drop or when you return to the screen. The pairing key stays in
   memory while the tracker screen is open. Tap Disconnect to clear it.
   If the phone needs to scan again, tap **Pair** on the CoreS3 after it
   disconnects. The board opens the menu automatically.

The CoreS3 sends the latest dashboard snapshot at up to 1 Hz. Current iPhone
builds use the notification service and request binary sensor data after
TLS pairing. The authenticated notification stream carries both record types.
With older firmware, the app shows **Dashboard only**. Earlier clients can
still read the dashboard using the original service and 20-byte GATT reads.

The export sends each received IMU sample at the configured 100 Hz and each
valid GNSS fix at 2 Hz on the dual-IMU CoreS3 profiles. The GNSS driver verifies
a 500 ms navigation period in receiver RAM and restores the previous
configuration on shutdown. The phone shows acceleration and gyroscope for
both IMUs, recent fixes on the map, observed rates, and sequence gaps. Export
starts with each authenticated connection. A 512-sample buffer covers about
2.5 seconds of acquisition at these rates while a connected receiver catches
up. If the buffer fills, the tracker delivers queued samples and reports an
incomplete export. Sensor acquisition and the display continue. The phone
also marks an export incomplete if it detects a sequence gap.
A terminal sensor failure closes the export connection and prevents a new
export until the tracker restarts. The phone records the interruption using
the existing format. Loss of GNSS fix alone does not end export.

Pairing is opt-in for each run. The TLS 1.2 PSK cipher is
`TLS_PSK_WITH_AES_128_GCM_SHA256` and the PSK identity is `nxrs-tracker-v1`.
TLS authenticates both peers through possession of a generated 256-bit key.
The key is shown on the device, used for a one-hour
session, and kept out of persistent settings. The display returns to the
graph when the phone authenticates, then shows **Linked** or **Paired** while
the key remains valid. Tap **Pair** again when the one-hour session expires.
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
180 ms without acknowledgment progress, it resends the oldest notification
first. If the acknowledgment advances only through that notification, the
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
Binary recordings encode the same monotonic timestamps at millisecond resolution.

The notification dashboard advertises `imu_scale_bits`. It contains one
pair of IEEE float32 scale bit patterns per IMU, or `null` for a float-only
source. New clients request timed export with `4e 58 52 53 03`. The batch
starts with `a5 03`, a little-endian 16-bit payload length and a signed
64-bit UTC offset. An offset of `i64::MIN` means UTC is unavailable.
The offset plus the sample's monotonic timestamp gives the absolute time
unless the sample was received before the UTC anchor.

A data batch carries up to 16 records. The low five bits of the tag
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

The `NXRS 01` and `NXRS 02` requests still select the original 32-bit
timestamp layouts. Version 1 uses full float records and an empty overflow
payload. Version 2 also accepts delta headers and identifies the first
missing source and sequence.

BLE and cellular share the telemetry stream publisher. Each connection keeps
one frame in progress and coalesces waiting snapshots to the latest value.
Sensor workers update shared latest readings through the observation service.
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
cargo nxrs build --app motion-tracker --profile m5stack-cores3-stamp-catm
```

Use your carrier’s IPv4 APN. Provide the collector’s IPv4 address, TLS port and
SHA-256 fingerprint of its DER-encoded leaf certificate as 64 hex digits.

```text
motion_tracker --cellular-apn YOUR_APN --collector IPV4:PORT --collector-pin SHA256
```

The collector receives v1 NDJSON records with `"kind":"summary"`. Each record
carries two IMU health strings in `imu`, `imu1_received_ms` when live, and the
latest GNSS fix or its health state. Raw IMU samples stay on the local USB and
BLE paths. Map tiles travel over BLE or the unmetered Wi-Fi relay.

By default the tracker starts at most one upload per minute, with a
288-byte limit per record including the newline. That caps summary payload
at about 0.42 MB per day during continuous operation. Carrier usage also
includes TLS, TCP and PPP traffic. Set `--cellular-report-secs 1..86400` to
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
and keeps one record in flight. BLE and cellular
share one TLS owner task while acquisition and the dashboard continue independently.
The Stamp profile uses bounded NuttX TCP write buffering. The unbuffered sender
waits for acknowledgments even on a nonblocking socket, which can delay BLE
when TCP retransmits. The buffered sender queues writes in a fixed kernel pool.
A modem that cannot recover command mode reports the fault and stops redialing.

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

The tracker retains operational `Info`, `Warn` and `Error` messages, including
reset causes, cellular state changes, authenticated collector connections and
faults. The application selects `log`'s `release_max_level_info` ceiling: builds
with debug assertions disabled compile out `Debug` and `Trace` calls and their
otherwise-unused formatting code. Changing a runtime filter cannot restore those
calls. Shared HALs and services do not impose this application policy.

BLE export queue high-water and maximum service-gap measurements are optional.
Ordinary builds omit their storage, collection and log formatting. To include
them in an optimized qualification image, enable the existing `probe` convention:

```sh
cargo nxrs build --app motion-tracker --profile m5stack-cores3-dual-imu \
  --features probe --out target/tracker-probe
```

The probe emits the same `Info` measurement line used by the simulator
qualification. It leaves the release log ceiling in place. A profile with
`diagnostics = true` also selects this probe through the application's diagnostic
metadata; enabling `probe` alone does not enable native tracing or heap probes.
Capture cleanup, overflow handling and fault reporting run in both builds.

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
