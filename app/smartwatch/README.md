# Smartwatch

The watch reference application displays the device's UTC time, battery
estimate, wellness readings, notifications and alarms on a 240×240 RGB565
screen. Touch switches between the watch face, activity values and alerts.
The entry point requires the display and accepts optional touch, battery,
activity IMU, optical PPG, skin temperature, persistent history and an
authenticated peer through portable capabilities. A watch
without touch can still display the clock and health readings. The application
uses the existing UI strip surface, native-pixel text and gesture recognizer. The
[health service](../../service/health/README.md#live-sources) coordinates
fresh activity, pulse and skin-temperature observations through the HALs.
The app supplies the selected devices, maps readings into its presentation
`Snapshot` and owns notifications, alarms and its history format.

## Try the watch without hardware

Run the scripted host scenario from the repository root. It supplies synthetic
observations and touch input to the same `Watch` presentation object used by
the firmware entry point.

```sh
cargo test --locked -p nxrs-native-integration --test smartwatch --release
```

To inspect the actual rendered frames, create a preview directory and run the
test with its optional framebuffer export.

```sh
mkdir -p target/watch-preview
NXRS_WATCH_PREVIEW="$PWD/target/watch-preview" \
  cargo test --locked -p nxrs-native-integration --test smartwatch --release
```

The PPM files are the simulated panel pixels after each event in
[smartwatch.json](../../tests/native/fixtures/smartwatch.json). The fixture
checks expected page selection, exact pixel agreement with a fresh full
repaint, missed touch rejection, partial display errors and recovery. Its
shared [scenario and panel model](../../tests/native/tests/support/wearable.rs)
uses explicit event IDs and monotonic simulated microseconds; host elapsed
time describes only the native fixture.

## Run the watch on native NuttX SIM

On Apple Silicon, build the qualification with the normal NuttX SIM tools:

```sh
cargo nxrs build --manifest-path tests/nuttx-std/smartwatch/Cargo.toml \
  --profile nuttx-sim-smartwatch \
  --target-c-source tests/nuttx-std/display/lcddev_lab.c \
  --target-c-source tests/nuttx-std/smartwatch/touch_input.c \
  --out target/nuttx-sim-smartwatch
python3 tests/nuttx-std/smartwatch/sim.py target/nuttx-sim-smartwatch/nuttx/nuttx
```

The qualification calls the same portable runtime as the smartwatch entry.
NuttX registers its normal LCD character device and UINPUT touchscreen. The
fixture supplies the headless panel and native touch reports, including a
malformed coordinate. It checks independent expected pixels after page changes,
the actual touch worker's terminal result and joined release of both device
leases. The console runner repeats the scenario without a reboot and bounds
each command.

Both consecutive runs passed with the steps value unavailable and the
display and touch leases released. The normal `smartwatch` command also
linked in the display/touch-only slice with all 134 ABI and math-provider
checks passing. To build that entry directly, use
`--app smartwatch` in place of the qualification manifest and omit the
test-only `touch_input.c` source.

The activity qualification extends that profile with the existing native
BMI270 I2C model. It scripts one step and a sensor fault, checks the actual
step glyph and then unavailable state, and verifies touch continues working.
The activity fixture uses the same 1 ms NuttX tick as the tracker SIM for
the BMI270 register-write delays. Both native images passed all 134 ABI
and math-provider checks. Two consecutive activity runs passed without
reboot, including step 0, step 1, unavailable after an injected I2C read
error, subsequent tab selection, and touch and display retirement.

```sh
cargo nxrs build --manifest-path tests/nuttx-std/smartwatch/Cargo.toml \
  --bin activity --profile nuttx-sim-smartwatch-activity \
  --target-c-source tests/nuttx-std/display/lcddev_lab.c \
  --target-c-source tests/nuttx-std/smartwatch/touch_input.c \
  --target-c-source tests/nuttx-std/smartwatch/activity_init.c \
  --target-c-source tests/nuttx-std/tracker-sim/devices.c \
  --out target/nuttx-sim-watch-activity
python3 tests/nuttx-std/smartwatch/sim.py target/nuttx-sim-watch-activity/nuttx/nuttx --activity
```

## Build the nRF5340 DK reference watch

```sh
cargo nxrs build smartwatch-nrf5340
```

This hardware profile inherits the DK's native tickless RTC and LCD
configuration. It selects a GC9A01 display at 8 MHz on SPIM3, a BMI270 at
400 kHz on I2C1 (address 0x68), and a MAX86141 at 2 MHz on SPIM2 (mode 0).
An nPM1300 shares the I2C bus at address 0x6b. Its read-only status indicates
input and charger state but does not provide a battery percentage. The
MAX30208 shares I2C1 at the stable even address 0x50, using the cooperative
conversion deadline without an extra worker.
The [display wiring](../../hal/display/README.md#nrf5340-dk-physical-panel-qualification)
and [DK bus bindings](../../platform/nuttx/nrf53/nrf5340/resources/nrf5340-dk.toml) specify
the connections. IMU and optical acquisition use periodic FIFO readiness
because no sensor interrupt pins are selected. Touch and BLE are optional and unbound in this reference.
The selected onboard QSPI NOR overlay shares an 8 KiB NVS partition and
separate raw history partition configuration with the voice recorder.

The normal Cortex-M33 Rust/NuttX image linked from clean revision `f11ece12`
with 232,840 bytes of flash and 10,124 bytes of static SRAM. The matched
`4ccff75c` profile used 231,436 bytes of flash and the same static SRAM.
The health-service ownership and typed fault handling cost 1,404 bytes of
flash with identical effective Kconfig. All 142 ABI and math checks passed.
The ELF and generated bindings
confirm the selected sensors, native LCDDEV, QSPI/NVS history and tickless
RTC idle path executing WFI. Native DMA storage includes 512 bytes for each
of the two SPI masters and QSPI, and 128 bytes for I2C. These are part of the
static SRAM total. Runtime heap, stack high-water, sensor timing, physical
panel output and power consumption require physical qualification.
The [connected-link comparison](../../tests/rtos-characterization/WEARABLE-RESULTS.md#connected-product-link-cost)
includes the native BLE/TLS and network-core controller image costs.
The explicit `nrf5340-dk-smartwatch-connected` profile builds both core images for
[native BLE/TLS link qualification](../../tests/nuttx-std/nordic-rptun/README.md#nxrs-ble-host-link-test).
The default remains offline pending hardware startup and credential qualification.

## Resource and lifecycle contract

A 240×240 full RGB565 frame would require 115,200 payload bytes. The application's
eight-row surface reserves 3,840 bytes once. The host Rust allocator probe
verifies that reservation and zero allocator calls in presentation, including
first draw, input-driven changes and display-error recovery. The simulated
panel keeps a full frame for verification outside firmware memory.

The scene compares header, main content, health cards and tab selection.
Unchanged scenes send zero pixel bytes; a minute change on the watch face
transfers the 96-row main region (46,080 bytes). The reference DK's 8 MHz
SPI panel requires at least 115.2 ms for a full transfer and 46.08 ms for
that update on the wire, before commands, driver overhead and scheduling.

The application uses one bounded 16-event inbox for the existing touch owner
and a coalesced latest-state refresh hint. It waits on touch, health changes,
peer readiness, storage completion, capture freshness, conversion/alarm deadlines,
the next minute or display retry. A lost touch invalidates
the gesture before the next admitted event; terminal touch loss is retained
even when the activity source is still running.
A partial display error invalidates the scene, retries at one-second intervals,
and exits with the last display error after three consecutive failures.
Touch acquisition is explicitly stopped and joined on exit; a worker failure
retains its typed touch error. The entry task
has a provisional 12 KiB reservation; native stack high-water, actual
display bus timing and runtime SRAM usage are to be measured on the
selected Nordic target.

The optional primary IMU uses the HAL stream API and requests 25–50 Hz
with at most 40 ms between nominal delivery opportunities. The HAL waits on
its configured readiness source (periodic FIFO wake in this SIM profile) and
drains the sensor on the acquisition task. The health estimator runs in the
ordered delivery callback and publishes the latest step count and conservative
capture-time expiry. Unchanged steps require no notification. Clock and battery
reads stay on the minute deadline. After 200 ms without fresh capture, or on
an absent, unsupported or failed IMU, the step value is unavailable and the
touch/display owner remains active. The watch joins the failed IMU session;
if retirement is incomplete, it retains ownership and retries after 20 ms
through the existing inbox wait. Shutdown also joins the IMU before returning.

Activity uses a dedicated fixed-storage estimator, a latest reader and one
shared pair of notification flags. The original combined health estimator
measured 248 bytes on the host; the split owners need matched measurement. No extra worker
is added beyond the existing IMU acquisition task (3,584-byte stack reservation
on 32-bit targets, 32 KiB on 64-bit targets). Actual target allocation sizes,
stack high-water and cycle costs still require matched Nordic measurement.

The optional optical sensor owns its SPI FIFO and acquisition task. Its
ordered callback runs the reusable pulse estimator. The IMU owner publishes
one fixed-size latest stationary interval directly to it, so no raw sample
queue, shared processing lock or additional service worker is needed. The
complete estimated optical timestamp interval must have recent stationary
evidence. A new movement segment invalidates preceding pulse estimates even
if the optical owner missed intermediate latest-value updates. The screen
also expires pulse values from their conservative capture age within 200 ms
and hides them when motion evidence is unavailable. Both acquisition
sessions retire before returning. The optical FIFO/provider tests are in
[the PPG HAL guide](../../hal/ppg/README.md). A combined native SIM fixture
uses the same SPI/GPIO and BMI270 I2C register models and tests the actual
pulse glyph, motion invalidation and joined sensor retirement:

```sh
cargo nxrs build --manifest-path tests/nuttx-std/smartwatch/Cargo.toml \
  --bin optical --profile nuttx-sim-smartwatch-optical \
  --target-c-source tests/nuttx-std/display/lcddev_lab.c \
  --target-c-source tests/nuttx-std/smartwatch/touch_input.c \
  --target-c-source tests/nuttx-std/smartwatch/optical_init.c \
  --target-c-source tests/nuttx-std/tracker-sim/devices.c \
  --target-c-source tests/nuttx-std/ppg/sim_init.c \
  --out target/nuttx-sim-watch-optical
python3 tests/nuttx-std/smartwatch/sim.py target/nuttx-sim-watch-optical/nuttx/nuttx --optical
```

Two native optical runs passed with actual 60 BPM display, movement
invalidation and joined retirement. Physical optical measurements remain separate.

The optional MAX30208 temperature source advances one conversion on the existing
watch wait point at 1 Hz. The HAL supplies its conversion deadline and capture-time
uncertainty. A sample is unavailable after two seconds from its conservative
capture time, or immediately on a fault. Close retains ownership until the HAL
reports retirement. No worker or sample queue is added. Health history retains
signed centi-degrees Celsius; the Activity page rounds to a tenth and refreshes
only its 8-row temperature strip (3,840 RGB565 bytes) when that displayed value
changes. See [temperature HAL](../../hal/temperature/README.md).

## Local history and paired controls

The watch can operate offline. A selected raw NOR partition and an existing,
nonzero eight-byte little-endian `watch.history-id` setting enable local health
history. The application never formats a real partition. An optional dedicated
storage task reserves a 4 KiB Rust stack, one native program block of scratch,
and two-slot command and reply channels. The display owner submits at most one
summary and one read concurrently. It keeps the input and sensor paths independent
of blocking erase/program operations. Normal exit closes admission, drains at
most one admitted summary and one read, and joins.

Every monotonic minute the watch attempts one summary of available steps, pulse
and temperature. A wholly unavailable observation is skipped. The next successful
record describes missed intervals using `Gap`; admission alone is not a durable
commit. Preserve retention stops at full capacity. Each record uses one erase
sector in the current recorder, so capacity planning must include this write
amplification (one 4 KiB sector per minute). The record's cursor survives reopen;
a new source stream ID begins at the next record ID and identifies its own
ascending minute sequence and device-clock timestamps. No total loss is inferred
across restarts. Activity's View History control shows four recent retained
positions in chronological order, with absent steps or pulse shown independently.
The storage task initializes that fixed window using at most four validated record
reads on reopen; successful commits update it without a new queue or worker.
History is unavailable when no usable records exist. See [recording service](../../service/recording/README.md).

Health payload format 3, version 1 is 17 bytes in little-endian order. One validity
byte (bits 0–3: UTC minute, steps, BPM, centi-degrees Celsius), then UTC minute
`u64`, steps `u32`, BPM `u16`, temperature `i16`. Absent fields are zero with their
validity bit clear.

The optional authenticated peer uses the existing BLE transfer and TLS-PSK owner.
The normal firmware requires a nonzero 32-byte `watch.peer-key` from an OS-protected
credential store and an admitted TLS provider; it otherwise stays offline. A peer
lease lasts one hour from startup. Current peer generation scopes notifications and
local history consent. Tap Activity's sync control to grant that peer a committed
range; tap again to revoke. A replacement must receive fresh local consent, and a
partially transferred record retires on revocation. Remote reads and resume offsets
are validated against committed records; live sample export is outside this watch
workflow.

Version 1 control payloads use a version byte, an operation byte and a bounded body.
Notifications (operation 1) carry unread `u16`, notification ID `u32`, and a title
of at most 32 supported ASCII bytes; all-zero count/ID clears state. Tap a displayed
notification to request dismissal (operation 0x81, ID `u32`); the peer publishes the
updated state. Operations 2 and 3 set UTC and arm an alarm using Unix seconds `u64`.
Operation 4 clears the alarm. A status reply (0x80) includes the request ID and one
status byte. History grant (0x82) includes the history ID and half-open first/next
record IDs (`u64` each) plus its ambiguity flag. The Alerts card can arm a local
one-minute alarm, cancel it or acknowledge a fired alarm even without a peer. The
alarm remains active across connection loss but is currently volatile and visual.

The host test uses the actual TLS peer and independent Python PSK client to verify
notification dismiss, UTC/alarm operations, denied history, exact recorded bytes,
resume offset and reconnect generation. Use the native host TLS qualification
profile and a Python 3.13+ executable with PSK support:

```sh
NXRS_PLATFORM=macos-tls NXRS_TEST_PYTHON=/path/to/python3.14 \
  cargo test --locked -p nxrs-smartwatch \
  actual_tls_peer_controls_and_resumes_committed_health_history -- --ignored
```

Native SIM exercises actual LCDDEV, UINPUT, BMI270, MAX30208 and RAMMTD/NVS
I/O. The history fixture uses periodic FIFO acquisition and the optical model
creates conversions from elapsed device time, independent of task scheduling.
The separate optical fixture checks GPIO interrupt delivery. The history model
supplies a stationary 60 BPM pulse for the first summary and motion-invalidated
pulse for the second. The test uses two
real one-minute observations with a local alarm in each run, reopens full storage and
independently checks the raw NOR records and checksums. It also verifies joined
retirement and samples whole-SIM heap and storage stack high-water:

```sh
cargo nxrs build --manifest-path tests/nuttx-std/smartwatch/Cargo.toml \
  --bin history --profile nuttx-sim-smartwatch-history \
  --target-c-source tests/nuttx-std/display/lcddev_lab.c \
  --target-c-source tests/nuttx-std/smartwatch/touch_input.c \
  --target-c-source tests/nuttx-std/smartwatch/history_init.c \
  --target-c-source tests/nuttx-std/recording/recording_fixture.c \
  --target-c-source tests/nuttx-std/tracker-sim/devices.c \
  --target-c-source tests/nuttx-std/ppg/sim_init.c \
  --target-c-source tests/nuttx-std/temperature/sim_init.c \
  --out target/nuttx-sim-watch-history
python3 tests/nuttx-std/smartwatch/sim.py target/nuttx-sim-watch-history/nuttx/nuttx --history
```

The clocked history fixture passed both one-minute summaries and full-storage
reopen on `96dcf289` and again after the health-service refactor (`f11ece12`). The records matched the independent byte/CRC oracle,
including distinct source IDs, 36.25°C and pulse validity. On SIM the history
screen and return reached the expected LCDDEV pixels in 480 and 472 µs
(after the refactor; previously 489 and 471 µs).
Storage stack high-water was 2,680 bytes (69,192-byte SIM reservation).
Whole-SIM heap returned to 1,398,048 bytes after each run, 512 bytes above its
first-use baseline, with peak 1,892,136 bytes and no retained watch tasks.
The refactor has the same heap peak, warm usage and storage stack high-water.
These measurements apply to the fixture without a synthetic injector thread.
The shared display model now allocates its 115,200-byte panel buffer once
on SIM. The same two-summary and full-storage test passed with a 2,007,344-byte
whole-SIM peak and 1,513,256-byte warm baseline, again 512 bytes above first
use and with no retained watch tasks.

The [Renode Nordic test](../../tests/nuttx-std/renode/README.md#smartwatch-display-temperature-and-history)
runs the ordinary watch entry with native TWIM temperature, modeled LCDDEV,
UINPUT and raw MTD. It checks tab pixels, idle wake and one-minute summaries
across two modeled boots.

Physical timing, panel/touch, power policy, secure credential provisioning and
native radio admission remain [#718](https://github.com/yongkyuns/nxrs/issues/718)
bench qualification work. The host TLS peer and native offline SIM test exercise
separate boundaries; the macOS SIM has no admitted native TLS entropy source.
