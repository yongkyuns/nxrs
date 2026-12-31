# ESP32-S3 DevKit QEMU IMU qualification

The `esp32s3-devkit-imu-qemu` qualification profile runs one Rust acquisition
program with the production IMU HAL and either the BMI270 or LSM6DSO chip driver.
The test registers an emulated I²C or SPI controller through the native NuttX
upper half. BMI270 supplies FIFO data, its sensor clock and a synthetic INT1
interrupt. LSM6DSO supplies tagged FIFO words and uses the HAL's periodic wake.

Prepare the [QEMU host tools](../../../docs/emulation.md#nuttx-qemu-prepare-the-host-tools)
for Linux, Apple Silicon macOS or Windows through WSL2. In a dedicated Bash
shell at the repository root, build and run the default combination.

```sh
source target/qemu-tools/environment.sh
python3 tests/nuttx-std/imu-qemu/run.py --build-dir target/imu-qemu \
  --sensor bmi270 --bus i2c
```

The default profile and the physical qualification extend the same DevKit IMU
wiring profile. Its declared overlay registers the modeled I²C and GPIO lower
halves. Select `--sensor` and `--bus` to build any combination in the table.
The runner applies the physical sensor overlay first and the fixture overlay
second. It uses the same build command as CI. To run a previously built image,
pass its output directory in place of `--build-dir`. The same production
driver and HAL run in both builds.

| Sensor | Bus | Model source | Physical overlay | Fixture overlay |
| --- | --- | --- | --- | --- |
| BMI270 | I²C | `bmi270_lower.c` | Default | Default |
| BMI270 | SPI | `bmi270_lower.c` | `bmi270-spi.toml` | `spi.overlay.toml` |
| LSM6DSO | I²C | `lsm6dso_lower.c` | `lsm6dso.toml` | `lsm6dso.overlay.toml` |
| LSM6DSO | SPI | `lsm6dso_lower.c` | `lsm6dso-spi.toml` | `lsm6dso-spi.overlay.toml` |

Physical overlays live under `tests/nuttx-std/imu-qualification/overlays/`.
Fixture overlays live alongside the model sources. Reuse the output directory
sequentially, or choose a different directory for each combination. See the
[sensor-bus tutorial](../../../website/guide/sensor-bus.md) for the complete commands.

The fixture checks six samples for sequence, SI units and nominal cadence at
100 Hz (BMI270) or 104 Hz (LSM6DSO). BMI270 also checks 10 ms capture timestamp
spacing. LSM6DSO currently reports reception timestamps. The fixture joins the
worker and checks sensor shutdown and resource cleanup. It checks the short
steady-state timeout after a valid burst, injects FIFO overflow and checks that
both the event and repeated joins report it. It then leaves the
FIFO empty and the interrupt low, checks `InterruptTimeout` for BMI270 or
`SampleTimeout` for LSM6DSO, and verifies recovery with six more samples. The I²C model checks address, native open and
close. The SPI model checks transaction lock, chip select and wire framing.
A further test delivers three bursts separated by 120 and 180 ms delays.
The interrupt model temporarily asserts an empty FIFO's IRQ and then holds
it high permanently. The short gap must recover, while a persistent empty
FIFO must produce `SampleTimeout`. After the fault, reopen, verify another burst and cancel the
session. Each runner verifies the selected driver and bus, pass reports and
shell status.

Every open must complete within one second of guest time. The test prints
`IMU_OPEN_MS` on initial startup and recovery. This catches scheduler-tick
rounding of the BMI270's microsecond register waits without modeling electrical
bus transfer time.

The [sensor-bus tutorial](../../../website/guide/sensor-bus.md) gives complete
commands for all four native QEMU builds and for running the same firmware
images with the browser ESP-EMU WebAssembly emulator. The existing ESP32-S3
QEMU workflow retains each combination's build record, console, and flash image
for reuse in the browser. Physical GPIO signaling, controller transfers, and
interrupt latency use the [separate hardware qualification](../imu-qualification/README.md).


## Browser and host qualification

All four sensor/bus combinations passed native QEMU and Chromium on Apple
Silicon macOS in the tutorial's original campaign. The browser runner saves
`browser-results.json` with the image and emulator hashes. Windows builds use
x86-64 WSL2 (or an existing CI build); native Windows browser execution remains
unmeasured. See the [browser replay instructions](../../../website/guide/sensor-bus.md#run-the-images-in-a-browser).
