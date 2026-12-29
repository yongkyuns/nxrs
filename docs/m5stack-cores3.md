# CoreS3 navigation and display

Use this reference to wire the M135 navigation module to a CoreS3 K128 or to
check which profile to build. The M135 supplies a u-blox NEO-M9N receiver and
a second BMI270. The base `m5stack-cores3-gnss` profile brings up the module
sensors. The [Motion Tracker build](../app/motion-tracker/README.md#cores3-and-m135-setup)
uses `m5stack-cores3-tracker` for automatic application startup and inherits
`m5stack-cores3-dual-imu` for both IMUs, the display, Bluetooth LE, and the Wi-Fi
station. Build the inherited profile explicitly for interactive NuttShell tests.
Check the board’s hardware revision and the tracker’s flash layout before
loading firmware.

```sh
cargo nxrs build event_demo-cores3
```

The board registers the buses and the profile binds devices to them. The GNSS
and IMU HALs own acquisition and publish typed events. The UBX and BMI270
drivers handle the chip protocols, and the BMI270 driver returns measurements
in SI units. Navigation projects WGS84 fixes into local coordinates.

| Resource | CoreS3 GPIO / setting |
| --- | --- |
| GNSS UART1 | TX17 → module RX; RX18 ← module TX; 921600 8N1, factory startup at 38400 |
| Sensor I²C0 | SDA12, SCL11; 400 kHz; 50 ms driver timeout |
| Module BMI270 | **0x68**; leave onboard CoreS3 BMI270 at 0x69 |
| Memory | 16 MiB quad flash; 8 MiB PSRAM (qualified tracker profile uses quad mode at 40 MHz) |

The dual-IMU tracker profile and its CatM and diagnostics variants run flash
in dual-I/O mode at 80 MHz. The CoreS3 default cache sizes are 32 KiB
instruction and 64 KiB data. The concurrent tracker qualification retained
full-rate BLE export and both estimators through the recorded GNSS outage and
three WPA2 reconnects using the larger caches. This reserved an additional
16 KiB of internal heap capacity on the tested board.

M-Bus silkscreen uses legacy ESP32 pin numbers, not CoreS3 GPIO numbers. Set
M135’s GNSS UART routing to legacy TX17/RX16, corresponding to CoreS3 TX17/RX18.
The M9N driver enables NAV-PVT and NAV-SAT in receiver RAM and restores their
previous rates on release. At startup the GNSS owner checks the configured
UART baud, falls back to the receiver's factory rate if needed, sets the new
rate in RAM and verifies it at the new speed. UART1 needs UBX input and output
enabled.
Select the module IMU’s alternate **0x68** address to avoid the onboard sensor.
The vendor documentation lists 0x69 while its sensor example uses 0x68; verify
the module address switch before applying power.
The navigation profile preserves PMIC and charger defaults and leaves
display, camera, audio and 5 V boost output disabled. Battery operation and module supply under load
remain hardware qualification gates.

The [Stamp CatM profile](../app/motion-tracker/README.md#stamp-catm-cellular)
adds the S003 SIM7080G on a separate UART. Rust negotiates PPP and NuttX
provides an IPv4 interface through its TUN driver. The tracker reads link
status through `cellular::Session`. Socket applications can use `std::net`.
Carrier attachment, power under transmit load and concurrent BLE still need
qualification on the physical stack. The magnetometer and barometer are
outside this profile.

References: [CoreS3](https://docs.m5stack.com/en/core/CoreS3),
[Module GNSS](https://docs.m5stack.com/en/module/Module_GNSS),
[vendor sensor example](https://github.com/m5stack/M5Module-GNSS/blob/main/examples/getSensorData/getSensorData.ino),
[Stamp CatM](https://docs.m5stack.com/en/stamp/Stamp_CatM).

### Acquisition wakes

The dual-IMU tracker profile binds the M135 PPS signal to CoreS3 GPIO10 on
M-Bus pin 2. Power off and set the M135's PPS bank to 1 OFF, 2 ON, 3 OFF.
The GNSS worker pairs kernel-timestamped rising edges with `UBX-TIM-TP` and
uses the NAV-PVT solution epoch to place each fix on the same boot monotonic
clock as the IMUs. Missing or ambiguous pairs use UART reception time.
Check `time_source` in the tracker's `--stream-usb` output. [M135 switch settings](https://docs.m5stack.com/en/guide/module_gnss/pins_change) ·
[NEO-M9N time pulse](https://content.u-blox.com/sites/default/files/NEO-M9N_Integrationmanual_UBX-19014286.pdf#page=56)

See the [GNSS capability guide](../hal/gnss/README.md) for the accuracy and
satellite data attached to a fix.

BMI270 IRQ and timer wakes use the same FIFO drain and typed-event path. At the
configured 100 Hz ODR and one-frame watermark, timer wakes are requested every
10 ms so fusion can predict per sample. The profile uses a 1 ms OS tick to limit
timeout quantization; scheduling and the sensor clock can still delay delivery.
The timer does not assert data readiness or invent samples; FIFO contents and
full/error status remain authoritative. Missed wake deadlines coalesce, and
cancellation wakes the wait immediately.

The [M135 v1.0 schematic](https://m5stack-doc.oss-cn-shenzhen.aliyuncs.com/561/SCH_Module_GNSS_V1.0.pdf)
leaves INT1/INT2 unconnected to the M-Bus. The stock profile omits `imu.irq-device`
and explicitly uses ODR-derived wakes. A wired board can supply a registered
rising-edge GPIO node; failure to acquire that configured IRQ remains an error.
Keep timing and device wiring in the driver, HAL, and profile layers. Treat
the sample rate as a configuration target and measure loss and timing with
your intended workload.

### Pair an iPhone and provide GNSS aiding

Use the [Motion Tracker pairing steps](../app/motion-tracker/README.md#live-iphone-data-over-bluetooth)
to see live sensor data. To supply public orbit data, configure the
[Tracker relay](../tools/tracker-map/README.md#public-live-aiding) and enter its
address in Nxrs Home before scanning the pairing code. The receiver can
acquire a fix autonomously when the relay is unavailable.

The [physical iPhone test](../tests/gnss-aiding-integration/RESULTS.md#public-live-aiding-through-an-iphone)
checks receipt by the M9 during simultaneous IMU recording. Use the
[cold-start comparison fixture](../tests/gnss-aiding-integration/ttff/README.md)
to measure time to first fix in your own conditions.

For the built-in microphones, use the separate
[CoreS3 microphone qualification profile](cores3-microphone.md).

## Built-in display

The `m5stack-cores3-display` profile targets the original CoreS3 with the
320 × 240 ILI9342C panel. M5Stack also ships ILI9342E panels with a different
initialization sequence. Select the display profile on an ILI9342C unit.
The profile dedicates SPI2 to the LCD because GPIO35 serves as both LCD D/C
and microSD MISO. Touch input is separate from display output.

Apps enable the `display` feature on `nxrs-device` and depend on `nxrs-display`
for the `Device` and `Display` traits. `device::display::primary_display().open()`
acquires the same panel as `display::open()`. `Display::draw()` takes a borrowed
row-major RGB565 rectangle and completes synchronously using a 640-byte scanline
buffer. `Display::draw_strip()` reuses the caller's mutable buffer and writes
one window. The BSP owns the SPI pins, AW9523B reset and AXP2101 backlight.
NuttX owns SPI transaction locking and the `/dev/spi2` endpoint.

The [motion tracker profile](../app/motion-tracker/README.md) also enables the
FT6336 touchscreen on I²C0. The BSP registers it with NuttX's FT5x06 driver,
which samples the shared bus only while the device is open. The touch HAL emits
single-contact events in display coordinates. The tracker receives those
events in its sensor inbox and owns gesture recognition, hit testing, plots
and pairing controls.

The motion tracker profile also binds the AXP2101 fuel gauge on I²C0. The
app reads `battery::Device::status()` through `device::battery`. The
AXP2101 driver implements the synchronous gauge contract over the existing
Rust I²C adapter. Reads leave the PMIC configuration untouched and use the
caller's task. Run `motion_tracker --battery` for a console snapshot.

~~~sh
cargo nxrs build --manifest-path tests/nuttx-std/display/Cargo.toml \
  --target m5stack_cores3_display \
  --out target/cores3-display
~~~

After installing the qualification image, run `display_qualification` from
NSH. Expect four vertical bars in red, green, blue and white, with a small
black square in the upper left, and the serial line
`DISPLAY PASS 320x240 RGB565`. The pattern checks color order, panel
orientation and edge coordinates visually. Host and target build validation
cover the software path. Physical display output remains unverified.

[CoreS3 hardware](https://docs.m5stack.com/en/core/CoreS3) and
[M5GFX panel initialization](https://github.com/m5stack/M5GFX/blob/master/src/lgfx/v1/panel/Panel_ILI9342.hpp)
describe the wiring and controller register values.

### LVGL qualification

NuttX builds LVGL 9.2.2. The Rust qualification draws one label through the
existing display HAL. It uses one 15 KiB RGB565 draw buffer and a 16 KiB LVGL
heap. The qualification C source only checks the Rust binding's ABI and LVGL
configuration at compile time.

~~~sh
cargo nxrs build --manifest-path tests/nuttx-std/display/lvgl/Cargo.toml \
  --target m5stack_cores3_display \
  --kconfig-enable GRAPHICS_LVGL --kconfig-enable LV_CONF_MINIMAL \
  --kconfig-enable LV_USE_LABEL --kconfig-set LV_MEM_SIZE_KILOBYTES=16 \
  --target-c-source tests/nuttx-std/display/lvgl/abi.c \
  --out target/cores3-lvgl
~~~

Run `lvgl_qualification` from NSH. Expect “CoreS3 display ready” centered on
the panel and `LVGL PASS 320x240 RGB565 (10 flushes)` on the console. Run it
again to check that the engine and display can be acquired again. Physical
panel output and touch input remain unqualified.

For a NuttX runtime check without hardware, use the same build command with
`--profile esp32s3-qemu-mock --features framebuffer --out target/cores3-lvgl-qemu`
in place of the platform, profile, and output options above. Boot
`target/cores3-lvgl-qemu/nuttx/nuttx.merged.bin` as the raw MTD drive on
Espressif QEMU's `esp32s3` machine. From NSH, run `lvgl_qualification` and
expect `LVGL FRAMEBUFFER PASS 320x240 RGB565 (10 flushes, 369 ink pixels, recovery)`.
The virtual display checks the order and contents of the RGB565 updates and
injects one write failure before two successful renders.

## Shared LCD and microSD bus

The default Motion Tracker profile shares SPI2 between the LCD and the
microSD card. NuttX serializes transactions with a priority-inheriting mutex.
The board switches GPIO35 between LCD D/C and SD MISO under that lock and
leaves it as an input until the SD driver has sent the release clocks. If the
MMCSD driver's bus lock is interrupted, it releases its slot lock and returns
the original error before changing SPI configuration or pins.

The card has its own 3.3 V rail (AXP2101 ALDO4), which can remain powered
during a processor reset. The CoreS3 schematic connects 10 kΩ pull-ups on
MOSI, SCK and MISO to the unswitched 3.3 V rail. The board deselects a powered
card and supplies release clocks, then drives all four SD signals low during
the 50 ms rail-off interval. It allows 40 ms for power to stabilize and
restores MISO as an input before clocking the card. Only the boot sequence
resets card power. A mounted filesystem must never
lose power as part of an automatic I/O retry.

The effective configuration uses both CPUs, a 1 ms scheduler tick, 400 kHz
card identification and 20 MHz SPI transfers in mode 0.
`ESP32S3_SPI_DMA` uses a 5,120-byte internal staging buffer for transfers
of at least 64 bytes. FAT uses indirect sector transfers
(`FAT_FORCE_INDIRECT`) so a filesystem operation does not retain the bus
for an arbitrarily large multi-block request. MMCSD automatic reinitialization
on I/O failure is disabled. The driver enables SD command and data CRC,
uses the controller's checked SPI exchanges and verifies a write's final card
status. It retries a failed single-sector read once, after stopping an
incomplete transfer or consuming a complete block with a bad CRC.
During accepted write programming,
the driver retains the card mutex, deselects the card, sends release clocks
and releases SPI ownership between 1 ms readiness polls. Each acquisition
restores the SD mode, word width and clock. The 500 ms programming deadline
remains in place. An uncertain write reports the sector range and error,
marks the card unavailable and returns without resetting or retrying it.
SPI DMA waits use the actual transfer length and clock, with a 50 ms
interrupt-delivery allowance.

The file owner batches small sequential writes and historical reads separately
from live acquisition and BLE. A card can still have its own internal write
latency or fail. The system keeps a bounded separate capture pool and reports
errors and overflows explicitly. The LCD can acquire SPI while the card
programs a block. Command and data-token waits still hold SPI, so their
native timeouts remain part of the worst-case display latency.

The native regressions cover interrupted lock acquisition, programming
completion and timeout, checked transfer failures and CRC rejection.
During CoreS3 qualification, a card accepted sector writes but remained
busy past 500 ms at both 20 MHz and 10 MHz. It subsequently remained in its
initialization state even with a separate CRC-enabled, polled SPI sequence
and the ESP32-S3 one-bit SDMMC controller. A long card-power interruption,
a temporary 3.4 V regulator setting and a complete PMIC power-on reset
did not recover it. The normal firmware reports the initialization failure
and starts the tracker without persistent storage. The exact electrical or
media cause requires a known-good card or measurement of the SD supply.
The current card cannot be formatted until it becomes ready.
Concurrent SD/LCD lock-hold time and touch response with sustained logging
remain unqualified.

## Peripheral fault handling

The shared I²C controller serializes an interrupt-driven transfer with its
owning CPU's ISR, masks and drains late completion on failure, and retires
caller buffers before another transfer. I²C transfer waits are configured for
50 ms in the dual-IMU profile. The IMU HAL distinguishes a missing IRQ, an
empty FIFO, overflow and a failed cleanup. The GNSS worker distinguishes
valid no-fix reports from silence, and retries interrupted setup I/O within
its existing transaction deadline. Both sensor HALs retain terminal errors
through join and admit a new session after successful cleanup.

SPI initialization and final release check mutex acquisition before changing
reference counts or interrupt/DMA state. The checked SPI exchange path delivers
descriptor and DMA completion failures to the LCD, MMCSD and other ioctl
clients. Motion Tracker retains its display owner after a recoverable I/O
error and retries a complete scene after 500 ms, independently of sensor and
radio progress. PIO and controller command waits have a wire-time deadline
plus 50 ms.
A command or DMA engine that cannot quiesce follows the retained fatal-reset
path. The native driver checks command completion again at the deadline to
allow for task preemption.

Touch startup rolls back the upper-half descriptor when lower-half startup
fails, and lower controls run outside the event publication lock. The existing
40 ms touch poll recovers after a failed work submission or I²C read. Three
consecutive failed reads report the cause once and release a stale single
contact. Successful reads report recovery and resume delivery. The BLE listener
holds its existing registration lock during native retirement, preventing a
concurrent open from replacing an owner while advertising is being stopped.
Neither change adds a worker or an unbounded queue.

The native fault controls exercise interrupted bus locks, failed touch opens,
lock ordering, transient and sustained touch faults, and the checked SPI
completion deadline. The [physical peripheral fixture](../tests/nuttx-std/tracker-radio-replay/README.md#physical-peripheral-failure-recovery)
exercises the actual SPI DMA and I²C controller with both CPUs running, while
live sensor acquisition and normal radio workers continue. SIL separately
exercises both IMU models over I²C and SPI, GNSS silence and reopen, native
display/touch ownership, and BLE transport recovery during repeated PPP loss.
Two 100-second CoreS3 recordings through three WPA2 reconnects each delivered
both IMUs at 101.5 Hz and 100.5 Hz and GNSS at 2 Hz, with zero missed samples
or interruptions. Both runs passed 160 SPI DMA exchanges, recovered from a
real I²C NACK, resumed touch polling after the injected errors and repainted
a complete scene after the rejected LCD strip. An earlier run exhausted the
992-sample capture pool during sustained controller transmit-credit pressure;
the phone reported the first missing sequence. An initial association also
timed out after a JTAG system reset. The later USB starts and reconnects
passed. SIL's controlled credit withholding, link loss and three complete
application restarts passed with gap-free export, stable warmed heaps and the
256-byte stack guard.

The matched production image grew from 1,511,112 to 1,511,356 bytes. Linked
flash code and read-only data grew by 920 bytes, with unchanged static IRAM
and DRAM. The only effective NuttX configuration change was enabling the
controller's existing checked SPI exchange interface. Both physical trials
returned to 144,160 bytes of free internal heap, and their joined PSRAM usage
differed by eight bytes. The final SIL run used 251 of 992 capture slots at
its peak and passed the 15% stack-headroom requirement. The communications
worker's lowest SIL headroom was 18.6%, below the 20% target.

### BLE link throughput and weak-signal recovery

A native HCI trace reproduced the capture overflow during normal live sensor
export. The controller advertised 12 ACL buffers of 251 bytes, and the
connection negotiated a 15 ms interval and 2 Mbps PHY. However, the effective
link-layer transmit length was only 27 bytes while the receive length was
251 bytes. Large notifications therefore occupied several radio packets.
The NuttX host now suggests the largest useful transmit length during HCI
initialization. The CoreS3 subsequently negotiated 251 bytes in both directions.
The [Bluetooth HCI specification](https://www.bluetooth.com/wp-content/uploads/Files/Specification/HTML/Core-54/out/en/host-controller-interface/host-controller-interface-functional-specification.html)
defines these separately negotiated limits and the suggested default length command.

The trace also caught a weak-signal stall with the corrected data length. HCI
commands still completed. Ten accepted ACL packets remained outstanding
while both counters stopped changing. The host's pending count agreed, the I/O buffer pool remained free, and the controller reported
no data-buffer overflow. Received signal strength fell from −75 to −94 dBm
with the 2 Mbps PHY. Subsequent 1 Mbps connections reached −97 to −99 dBm, with supervision
timeouts and another incomplete export. These measurements establish an RF
link failure independently of the native credit accounting. The ESP32-S3
[RF characteristics](https://documentation.espressif.com/esp32-s3_datasheet_en.pdf)
list typical receiver sensitivities of −93.5 dBm at 2 Mbps and −97.5 dBm at
1 Mbps at the specified packet-error threshold. Link-layer negotiation remains
active, and any loss that exhausts the bounded capture storage remains explicit.

With the corrected data length, a separate 100-second dual-core CoreS3 test
with live physical sensors and the display enabled completed three addressed
WPA2 reconnects. The iPhone archive contained 10,153 and 10,053 IMU samples
and 200 GNSS samples, with no missing sequences or recording interruptions.
The subsequent six-minute recording delivered 36,542 primary IMU samples,
36,180 secondary IMU samples and 720 GNSS samples, with no missing sequences
or interruptions. Addressed WPA2 reconnects completed at 65, 223 and 350
seconds. Both cores and the display remained active. At the end of the
instrumented run, all 15,186 submitted ACL packets had completed. Outstanding
packets never exceeded the 12 controller credits, and no HCI receive errors
or data-buffer overflow events were observed. The measured RSSI varied from
−105 to −67 dBm during the successful run, so an isolated RSSI reading is not
an export-failure criterion. Sustained radio link loss still limits delivery.
Internal free heap was 146,856 bytes before startup and 144,088 bytes after
shutdown, and the corresponding PSRAM free values were 8,331,248 and
8,335,032 bytes. The matched production image increased by 48 bytes, from
1,511,356 to 1,511,404 bytes. Linked flash text and read-only data increased
by 108 bytes, with identical static IRAM, DRAM and effective native configuration.
The wide-link QEMU Protobuf export control also passed with zero sequence gaps
and a peak capture depth of 14 of 992 slots. Communications stack headroom
was 18.6%, above the existing 15% minimum, with the 20% warning retained.
See the [radio replay fixture](../tests/nuttx-std/tracker-radio-replay/README.md#controller-transmit-data-length)
for the data-length check and the automated phone recording.
