# Recorded IMU/GNSS playback on CoreS3

Use recorded measurements to exercise Motion Tracker's acquisition, estimator,
display and communications workload on the CoreS3. A build overlay replaces the
IMU and GNSS data sources with a recording embedded in the firmware image.
The recording is read from flash through bounded cursors; it does not require
an SD card, a filesystem mount or a recording-sized heap buffer.
This follows the [firmware test pattern](../docs/architecture.md#test-firmware-with-emulated-devices)
at the IMU and GNSS capability boundary.

The selected profile still determines the IMU count. With the dual-IMU profile,
both cursors replay the same measured IMU stream into separate estimators. This
exercises the two-filter CPU and lifecycle workload. It does not supply two
independent sensor observations or qualify physical sensor disagreement handling.
Navigation remains part of normal tracker startup.

## Prepare and build

From the NXRS repository root, point the preparation tool at a local
[`imu_gnss_fusion`](https://github.com/yongkyuns/imu_gnss_fusion) checkout containing
the hosted dataset. The tool uses only the Python standard library:

```sh
python3 tools/prepare-sensor-playback.py --source /path/to/imu_gnss_fusion
cargo nxrs build --app motion-tracker --profile m5stack-cores3-dual-imu \
  --overlay target/playback/covered-parking-urban-drive-gnss-outage-001.toml
```

The preparation command writes three generated files under `target/playback/`:

| File | Purpose |
| --- | --- |
| `covered-parking-urban-drive-gnss-outage-001.bin` | Versioned measurement stream embedded in the image |
| `covered-parking-urban-drive-gnss-outage-001.json` | Source revision, input/output SHA-256, counts, original and relative epochs, and GNSS gaps |
| `covered-parking-urban-drive-gnss-outage-001.toml` | Overlay selecting the adjacent binary |

The overlay resolves the dataset relative to its own directory:

```toml
[playback]
dataset = "covered-parking-urban-drive-gnss-outage-001.bin"
```

Use `--output path/to/recording.bin` to choose another output location. The JSON
manifest and TOML overlay are written beside it. A direct generic replay package
directory is also accepted as `--source`. Generated recordings are not checked
into NXRS. The build receipt tracks the selected bytes as build inputs.

After the normal firmware deployment procedure, run the ordinary command in the
device's NuttX shell:

```text
motion_tracker
```

The dataset starts with IMU measurements and supplies its first GNSS fix about
104.31 seconds later. Alignment still requires the filter's normal evidence.
An initial unavailable navigation result is expected; preparation does not load
a reference pose, mount or heading to bypass startup.

With info logging enabled, each configured IMU reports the common start epoch:

```text
playback id=<device-id> capture_us=<epoch> duration_us=2148502716 imu_records=213790 gnss_records=3710
```

These records use the `imu::playback` log target and the tracker's existing system
log path. `capture_us` is the common local monotonic epoch; both IMU records must
agree. It is neither UTC nor the original dataset timestamp. Subtract it from a
published capture timestamp to obtain the recording-relative epoch, then add
`source_start_us` from the JSON manifest to recover the original rounded source
epoch.

At the common recording end, the playback sessions complete. The tracker retires
those sources and reports them as unavailable; this is completion of a finite
fixture. An unbounded `motion_tracker` invocation keeps running after the sources
finish. For a complete run followed by joined shutdown, use the existing bounded
command `motion_tracker --interval-ms 200 --frames 10800`. It runs for about
36 minutes and reports the expected unavailable-sensor exit status after EOF.
Wait for the app to exit before starting it again; the next app lifetime opens
fresh estimators and restarts the recording with a new common epoch. See the
[recorded navigation qualification procedure](../tests/nuttx-std/tracker-sim/README.md#recorded-navigation-and-resource-qualification)
for complete-input and shutdown checks.

## Source and measurement contract

The prepared fixture is **Covered-parking urban drive, GNSS outage 001**, from
`web/datasets/covered-parking-urban-drive-gnss-outage-001/` in upstream revision
`9be33dfec980dbbaf318963bf9887f994bbef403`. Its package uses
`generic-replay-v1`. Only these two files are inputs:

| Input | Rows | Compressed bytes | SHA-256 |
| --- | ---: | ---: | --- |
| `imu.csv.gz` | 213,790 | 6,482,336 | `2c78534d6e163174090d40975d7d36b2911fee393b5eef278333e6783e11ddb4` |
| `gnss.csv.gz` | 3,710 | 212,877 | `aac22e84e37e6b829d6aaa33cbb3d5c852732315a8e326012fec14d44bb96816` |

The source manifest SHA-256 is
`8c21098a86cf21a966cbd2173d4a8d232d7531fdb1a3c57ab2b6b92ae1f92d66`.
The prepared binary occupies **6,223,624 bytes** (about 5.94 MiB); its SHA-256 is
`eda1dbfea79eeae89b5252e2085257347e08d2af68c3d17d0a67b2ec71920e14`.
The generated JSON records the actual source checkout and revision for each run.

IMU gyro values remain radians per second, and acceleration remains specific
force in metres per second squared. Both retain the recording's fixed calibrated
sensor axes. The exporter does not rotate them into the board or car axes, remove
gravity, or use reference mounting. The recorded acceleration points mostly
along positive sensor Z during early quiet samples; the filter must learn this
installation through its normal initialization.

GNSS latitude/longitude remain degrees. Height is copied unchanged under the
upstream WGS84 ellipsoid-height contract. Velocity and uncertainty axes are
north/east/down. Standard deviations remain metres and metres per second;
they are not variances. The runtime maps the three position and velocity
standard deviations into NXRS's scalar receiver accuracy fields as follows:

| HAL field | Mapping |
| --- | --- |
| Horizontal accuracy (`hAcc`) | `max(position_std_n, position_std_e)` |
| Vertical accuracy (`vAcc`) | `position_std_d` |
| Speed accuracy (`sAcc`) | `max(velocity_std_n, velocity_std_e, velocity_std_d)` |

This conservatively expands the diagonal per-axis uncertainty for an anisotropic
input. Every row in this fixture already has equal horizontal position standard
deviations and three equal velocity standard deviations, so the mapping loses
no anisotropy here. It does not recover cross-covariance or a confidence ellipse.

The historical `heading_rad` column is ordinary or held course and is omitted.
Runtime course and UTC remain unavailable. Horizontal speed may be derived from
the NED velocity for display; it supplies no independent heading measurement.
`reference_position`, `reference_attitude`, `reference_mount` and
`reference_motion` are never opened by the exporter. Upstream describes these
as reference estimates for evaluation, not independent physical ground truth.

The generic package does not identify the original hardware's averaging window,
UTC clock qualification or independent calibration evidence. Playback preserves
the interval-mean interpretation used by upstream's recorded-input tests. It
does not establish those original acquisition properties independently.

## Time and continuity

For bounded SIL scenarios, `--window START_S END_S --output recording.bin`
selects an inclusive range of the original source timestamps. The complete
source package is checked against its manifest first. The sidecar records the
selected source window, actual retained counts, original epochs and gaps.
The default command still prepares the entire recording.


Each source timestamp is rounded to the nearest microsecond, with half values
rounded upward. The earliest measured input supplies the common origin:
`source_start_us = 191158`. Each record stores its original rounded epoch minus
that origin. This is a recording-relative monotonic timeline, not UTC.

The complete measurement span is **2,148.502716 seconds**. The IMU has no missing
intervals and a physical cadence near 10,049.641 microseconds. Its quantized
capture intervals alternate between 10,049 and 10,050 microseconds. The header's
nominal period is **10,050 microseconds** and remains constant in
`ImuSample.sample_interval_us`; actual per-record capture epochs are preserved.
Changing that nominal field for every rounded interval would falsely report
repeated sample-rate changes to the estimator.

GNSS is normally spaced by 500 milliseconds. The original source has gaps of
1, 3, 1, 127.5 and 59 seconds. The two long gaps run from 1122.5 to 1250 seconds
and from 1447 to 1506 seconds in the source timeline. They remain empty intervals
in playback. No repeated, interpolated or reference-derived fixes fill them.
The JSON sidecar records both source seconds and recording-relative microseconds
for every GNSS gap.

All device cursors must use the same playback start instant and preserve the
recording's elapsed time. A delayed dispatch retains the recorded capture epoch;
the current reception time cannot make it fresh. Stop and restart require the
normal acquisition lifetime barrier. A restarted recording needs a new common
epoch and fresh estimator histories. End of recording is not permission to wrap
timestamps into the same lifetime.

Version 1 requires a nominal IMU period from 1 to 1,000,000 microseconds and a
continuous cadence within one microsecond of that period after rounding.
The preparation tool rejects IMU gaps, duplicate epochs,
time reversal, unavailable 3D GNSS fields, invalid accuracy and values that cannot
be represented in their stored types. Full velocity covariance extensions are
also rejected because this version stores diagonal uncertainty only. Source
hashes, row counts and time spans must match the package manifest.

## Binary format, version 1

All integers and IEEE-754 floating-point fields are little-endian. Records are
packed; do not cast an arbitrary byte offset to an aligned native struct. The
file contains the 64-byte header, then all IMU records, then all GNSS records.
There is no reference section, UTC, heading prior, compression or per-row
allocation. Sequence numbers are the one-based row indices of each stream.

### Header: 64 bytes

| Byte offset | Type | Field |
| ---: | --- | --- |
| 0 | 8 bytes | Magic `NXRSPL01` |
| 8 | `u16` | Format version, `1` |
| 10 | `u16` | Header size, `64` |
| 12 | `u32` | Reserved, `0` |
| 16 | `u32` | IMU record count |
| 20 | `u32` | GNSS record count |
| 24 | `u32` | Nominal IMU interval in microseconds |
| 28 | `u32` | IMU record size, `28` |
| 32 | `u32` | GNSS record size, `64` |
| 36 | `u32` | Final relative capture epoch in microseconds |
| 40 | `u64` | Source origin in microseconds |
| 48 | `u64` | IMU section byte offset, `64` |
| 56 | `u64` | GNSS section byte offset, `64 + 28 × imu_count` |

The total length is `64 + 28 × imu_count + 64 × gnss_count`. Relative timestamps
limit one file to 4,294.967295 seconds. The exporter rejects overflow rather than
truncating or wrapping it. Readers check the magic, version, reserved field,
record sizes, offsets and checked total length before opening cursors.

### IMU record: 28 bytes

| Byte offset | Type | Field |
| ---: | --- | --- |
| 0 | `u32` | Relative capture microseconds |
| 4, 8, 12 | Three `f32` | Sensor X/Y/Z gyro, radians per second |
| 16, 20, 24 | Three `f32` | Sensor X/Y/Z specific force, metres per second squared |

### GNSS record: 64 bytes

| Byte offset | Type | Field |
| ---: | --- | --- |
| 0 | `u32` | Relative capture microseconds |
| 4, 12, 20 | Three `f64` | Latitude degrees, longitude degrees, ellipsoid height metres |
| 28, 32, 36 | Three `f32` | North/east/down velocity, metres per second |
| 40, 44, 48 | Three `f32` | North/east/down position standard deviations, metres |
| 52, 56, 60 | Three `f32` | North/east/down velocity standard deviations, metres per second |

## Verification scope

Run the exporter tests from the repository root:

```sh
python3 -m unittest discover -s tools/tests -p test_prepare_sensor_playback.py -v
```

These tests check binary layout, original units and axes, microsecond epochs,
GNSS outages, reference exclusion, source integrity, reproducibility, rejection
of unsupported input and bounded preparation memory growth. Actual HAL/session
tests use short recordings to check shared clocks, drop counts, Busy admission,
cancellation, common end-of-recording, reopened sessions and retained failures:

```sh
cargo test --locked -p nxrs-native-integration --test device_playback
```

After preparation, the full numerical regression feeds all decoded measurements
in timestamp order to two independent estimators. It runs without wall pacing
and does not change the production playback rate:

```sh
cargo test --locked --release -p nxrs-native-integration --test device_playback \
  full_recording_initializes_and_recovers_navigation_without_reference_inputs \
  -- --ignored --nocapture
```

The test looks for the default generated binary, or accepts a test-only
`NXRS_TEST_PLAYBACK_DATASET` path. It checks usable, aligned navigation before and
after the long GNSS outage, continued inertial pose progress during the outage,
equal independent replay histories and zero rejected inputs.

### Recorded host result

The [navigation manifest](../service/navigation/Cargo.toml) pins the fusion revision.
Its default covariance batch spans up to five prediction-only IMU intervals and starts again after each
covariance commit. Vehicle constraints retain their independent ten-interval
stride. The recorded baseline below was measured with revision
`baa0f38a4a5168c05c1c1f57549d67da115b54cc`.

Both estimators consumed all 213,790 IMU records and 3,710 GNSS
records with default configuration, no reference inputs, no rejected measurements
and no IMU discontinuities. Their observed histories matched throughout.

| Observation | Measured result |
| --- | --- |
| First observed solution | Source epoch 121.691319 s |
| First observed usable solution with tilt and yaw ready | Source epoch 125.711175 s |
| Usable, tilt-ready and yaw-ready samples before the first long outage | 23 observations in source epochs 1100–1122.5 s |
| Inertial progress within the outage | 126 advancing snapshots over 125.620514 s, with unchanged GNSS sequence |
| Readiness during the observed outage | All 126 snapshots remained navigation-usable, tilt-ready and yaw-ready |
| First observed usable solution after GNSS resumed | Source epoch 1250.034870 s |
| Usable, tilt-ready and yaw-ready samples after the outage | 30 observations in source epochs 1280–1310 s |
| Final solution | Advanced beyond source epoch 2148 s |
| Accelerated host test elapsed time | 70.458 s for both estimators |

Snapshots were observed approximately once per source second. The elapsed host
time is a regression-run measurement; it does not predict the CoreS3's throughput.
This check establishes initialization, continuity and recovery for the exported
measurement stream. It does not compare position or attitude against reference
estimates or establish physical navigation accuracy.

### Target qualification

The CoreS3 CI build checks the selected playback catalogue and the recording's
SHA-256 in the build receipts, then requires exactly one complete copy of the
prepared recording in the final `nuttx.bin`. It also checks the linked windowed
ABI and final flash, image and static RAM budgets. Its retained build log,
`resolved-profile.json`, `provider-selection.json`, `footprint.json`, ELF and image
provide target-build evidence for the full recording.

These host checks do not measure CoreS3 flash placement, worker stack high-water,
sustained CPU time, deadline misses or display/communications coexistence.
Those remain target qualification requirements for the complete image, including
both estimators when the profile configures two IMUs. Playback also does not
qualify the physical IMU bus, FIFO,
interrupt timing, receiver UART or PPS path that it replaces.
