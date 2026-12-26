# Smartwatch

The watch reference application displays the device's UTC time, battery
estimate, wellness readings and notification count on a 240×240 RGB565
screen. Touch switches between the watch face, activity values and alerts.
The entry point requires the display and accepts optional touch, battery,
activity IMU and optical PPG through the portable device catalogue. A watch
without touch can still display the clock and health readings. The application
uses the existing UI strip surface, bitmap text and gesture recognizer. Source
owners supply a `Snapshot` with missing or stale data represented by absent values.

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
cargo nxrs build --app smartwatch --profile smartwatch-nrf5340
```

This hardware profile inherits the DK's native tickless RTC and LCD
configuration. It selects a GC9A01 display at 8 MHz on SPIM3, a BMI270 at
400 kHz on I2C1 (address 0x68), and a MAX86141 at 2 MHz on SPIM2 (mode 0).
An nPM1300 shares the I2C bus at address 0x6b. Its read-only status indicates
input and charger state but does not provide a battery percentage. The
MAX30208 shares I2C1 at the stable even address 0x50, using the cooperative
conversion deadline without an extra worker.
The [display wiring](../../hal/display/README.md#nrf5340-dk-physical-panel-qualification)
and [DK bus bindings](../../platform/nuttx/resources/nrf5340-dk.toml) specify
the connections. IMU and optical
acquisition use periodic FIFO readiness because no sensor interrupt pins
are selected. Touch and BLE are optional and unbound in this reference.
The selected onboard QSPI NOR overlay shares an 8 KiB NVS partition and
separate raw history partition configuration with the voice recorder.

The display/IMU/optical Cortex-M33 Rust/NuttX baseline linked with 191,208 bytes of flash
and 9,416 bytes of static SRAM; all 134 ABI checks and the target math check
passed. The ELF contains the actual native sensor/device implementations and
the RTC idle path executes WFI. The two SPI masters reserve 512 bytes each
for DMA, and the I2C master reserves 128 bytes; these buffers are included
in the static SRAM total. These measurements precede the PMIC and history
addition. The combined storage, PMIC and temperature build, runtime heap,
stack high-water,
sensor timing, physical panel output and power consumption still require
qualification.

## Resource and lifecycle contract

A 240×240 full RGB565 frame would require 115,200 payload bytes. The application's
eight-row surface reserves 3,840 bytes once. The host Rust allocator probe
verifies that reservation and zero allocator calls in presentation, including
first draw, input-driven changes and display-error recovery. The simulated
panel keeps a full frame for verification outside firmware memory.

The scene compares header, main content, health cards and tab selection.
Unchanged scenes send zero pixel bytes; a minute change on the watch face
transfers the 96-row main region (46,080 bytes). An assumed 32 MHz SPI panel
would require at least 28.8 ms for a full transfer and 11.52 ms for that update,
before commands, driver overhead and scheduling.

The application uses one bounded 16-event inbox for the existing touch owner
and a coalesced activity refresh hint. It waits on touch, activity changes,
capture freshness, the next minute or display retry. A lost touch invalidates
the gesture before the next admitted event; terminal touch loss is retained
even when the activity source is still running.
A partial display error invalidates the scene, retries at one-second intervals,
and exits with the last display error after three consecutive failures.
Touch acquisition is explicitly stopped and joined on exit; a worker failure
retains its typed touch error. The entry task
has a provisional 12 KiB reservation; native stack high-water, actual
display bus timing and runtime SRAM usage are to be measured on the
selected Nordic target.

The optional primary IMU uses the existing IMU service and requests 25–50 Hz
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

The Nordic image has passed native link qualification. Physical optical
measurements remain pending. Optional skin temperature acquisition, recorder,
authenticated peer, notification content, alarm, power policy and physical
Nordic touch binding
remain in [#674](https://github.com/yongkyuns/nxrs/issues/674) and its
child issues. The host test establishes portable presentation behavior and
allocation cost at the modeled display boundary. The host fixture also drives
the firmware's bounded input loop through touch and closed-input exit. Native
SIM executes the production display, touch and optional IMU interfaces with
emulated devices. Physical panel and sensor timing and Nordic resource
measurements remain separate gates.
