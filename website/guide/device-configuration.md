# Configure devices

Use this guide to connect an implemented capability or chip driver to a board resource, give the device a stable name, and inspect or test the resulting binding. For the underlying model of devices, resources and aliases, see [Device composition and builds](composition.md).

## Add a peripheral

First determine which of these cases applies:

| Situation | Work needed |
| --- | --- |
| Supported device on an already registered bus | Add the device and alias to a profile or overlay |
| Supported device on a new bus or pin arrangement | Add the BSP resource mapping and supported native configuration, then the device |
| New chip using an existing bus contract | Implement and test the chip driver, declare its binding, register the optional dependency, then compose an instance |
| Native NuttX device driver with a new control operation | Enable/register the native device and implement the capability's minimal ABI binding |
| New board or controller support | Bring up the NuttX BSP before adding NXRS resource declarations |

For a chip driven by NXRS over a raw bus, NuttX initializes the controller and registers the bus endpoint. The Rust driver owns the chip protocol. If the HAL uses a native NuttX device driver, enable that driver and register the device in board bring-up, then check that its file operations or ioctls match the HAL provider. If the device uses a wired interrupt, qualify the pin, trigger and readiness path on the board as well. See [Prepare the NuttX BSP](add-board.md#prepare-the-nuttx-bsp).

With a supported driver and bus, add a device to the profile or overlay. If the bus is new to the profile, add a resource that selects its registered BSP binding and supplies bus and pin settings. The device names that resource, its driver-compatible string, and settings such as an address. An alias gives the app a stable device name. The [CoreS3 example](#add-a-second-sensor-on-cores3) shows the files and commands.

For a new driver in an existing composed capability family, implement the peripheral contract and declare the supported combinations in the driver's `bindings.toml`. Register an optional NuttX path dependency in the selected composition crate, either in the SDK or the product workspace. Build support enables its Cargo feature and generates the typed wiring for the selected device. See the [driver registration example](../../platform/device/README.md).

A new capability also needs its own HAL contract and provider. If it will participate in the device catalogue, add the corresponding composition support; a binding declaration by itself cannot introduce a new subsystem. The [composition reference](../../docs/peripheral-composition.md) identifies the currently implemented families.

## Named LED access

Declare `led` as a direct application dependency for the HAL traits, and
enable the `led` feature on the application's `device` dependency.
For a NuttX profile, add an alias to the existing LED configuration:

```toml
[composition]
version = 1
mode = "hardware"

[hal]
led = "nuttx"

[led]
device = "/dev/userleds"

[aliases]
led_status = "led"
```

```rust,ignore
use led::{Device, Led};

let mut leds = device::led::status().open()?;
leds.set(0, true)?;
```

`status()`, `led()` and `primary_led()` refer to the same LED set, whose ID is
`led`. Their `open()` methods share ownership with `led::open()` and native
`UserLeds::open()`: while any handle is active, another open returns `Busy`.
Aliases name the whole set, not an individual LED index or another physical
endpoint. Only one LED set is currently supported. No bus or chip table is
required; omitting `[led]` keeps the `/dev/userleds` default. Existing profiles
without a composition header retain default accessors; configured aliases
require version 1 and the NuttX provider. Mock and unbound builds expose the
fixed default accessors.

## Named audio access

Enable `audio` on `device` and depend directly on `audio` for its
`Device`, `Capture` and `Stream` traits. `device::audio::primary_audio().open()`
and `.stream()` share the same microphone as the default audio
functions. Add `audio_<name> = "audio"` under `[aliases]` in a composition v1
profile to name that endpoint. The [audio guide](../../hal/audio/README.md)
shows the complete profile and explains slot selection, asynchronous stream
startup and ownership retained after failed cleanup.

## Named display access

Enable `display` on `device` and depend on `display` for capability traits. A NuttX profile selects its registered display endpoint and composition aliases. The [display HAL guide](../../hal/display/README.md) documents the complete profile, open and drawing contract.

## Named touch access

Enable `touch` on `device` and depend on `touch`. Configure the registered input endpoint and logical aliases in the profile. See the [touch HAL API](../../hal/touch/src/lib.rs) for acquisition, event handling and shutdown.

## Named camera access

Enable `camera` on `device` and depend on `camera`. Select a supported video endpoint and capture settings in the profile. The [camera HAL guide](../../hal/camera/README.md) covers named access, borrowed frames, configuration and cleanup.

## Required and optional devices

Cargo enables the capability APIs the app uses. The profile determines which
implementations are available on the target. A missing binding leaves the HAL
unbound. Handle `Unsupported` when opening the device according to application
policy. A device declared in the profile can still fail to open if it is missing
or fails to initialize.

For an optional build-time check that rejects profiles lacking a binding, list
the capability in the application manifest.

```toml
[package.metadata.nxrs]
required-capabilities = ["camera"]
```

`cargo nxrs build` rejects a profile with a missing required binding before
compilation. A mock binding in a qualification profile can satisfy this
check. Opening a physical device verifies that acquisition can start.

## Add a second sensor on CoreS3

The [CoreS3 profile](../../platform/nuttx/esp32s3/cores3/profile.toml) configures a CoreS3
with the M135 GNSS module. The [CoreS3 NuttX board](../../platform/nuttx/esp32s3/cores3/board/Kconfig)
adds the board and its `nsh` defconfig. Its `board_late_initialize()` calls
NuttX's shared `board_i2c_init()`. The [resource mapping](../../platform/nuttx/esp32s3/cores3/resources/esp32s3-m5-cores3.toml)
enables I²C0 master mode and the I²C character driver, so that initializer
registers `/dev/i2c0`. The profile’s [device overlay](../../platform/nuttx/esp32s3/cores3/profiles/gnss-imu.overlay.toml)
selects that bus as `sensor_bus` and configures the M135’s BMI270 at `0x68`. Both sensors use the same registered
bus endpoint. Each sensor address is handled by the Rust driver.

If you are inspecting the native BSP separately, follow [native BSP setup](add-board.md#prepare-the-nuttx-bsp) for `esp32s3-m5-cores3:nsh`. In `make menuconfig`, enable `ESP32S3_I2C0`,
`ESP32S3_I2C0_MASTER_MODE`, and `I2C_DRIVER`, and set SDA to GPIO12 and SCL
to GPIO11. The defconfig already enables late initialization. The NXRS
build supplies these resource settings from the profile.

Use the CoreS3 K128's onboard BMI270 at `0x69` as the second device.
Verify the M135 uses `0x68` to avoid an address conflict. Save this overlay
as `second-bmi270.toml` in the repository root. It selects periodic FIFO
acquisition without a GPIO interrupt binding.
[CoreS3 pin and address map](https://docs.m5stack.com/en/core/CoreS3) ·
[M135 wiring and address](../../docs/m5stack-cores3.md)

```toml
[devices.backup_imu]
compatible = "bosch,bmi270"
bus = "sensor_bus"
address = 0x69

[devices.backup_imu.wake]
kind = "periodic"

[aliases]
imu = "imu"
imu_secondary = "backup_imu"
```

The first alias keeps the existing sensor primary. The second makes the new
device available as `device::imu::secondary()`. With periodic wake, the
HAL wakes at the configured delivery interval and drains available FIFO samples.
The two devices share the bus and have separate acquisition sessions.

```sh
cargo nxrs profile --platform cores3 --overlay second-bmi270.toml
cargo nxrs build dual_imu_demo-m5stack_cores3_gnss --overlay second-bmi270.toml --dry-run
cargo nxrs build dual_imu_demo-m5stack_cores3_gnss --overlay second-bmi270.toml --out target/cores3-dual-imu
```

The resolved profile should list both addresses on `/dev/i2c0`. On a CoreS3
development unit with its firmware and settings backed up, enter USB download mode and replace `PORT` below with
the board's serial port. This profile uses ESP32-S3 Simple Boot.
[CoreS3 download mode](https://docs.m5stack.com/en/core/CoreS3)

```sh
esptool.py -c esp32s3 -p PORT write_flash -fs detect -fm dio -ff 40m 0x0000 target/cores3-dual-imu/nuttx/nuttx.bin
```

Reset the board and open NSH over USB serial. With the M135 fitted,
use `ls /dev` to check for `i2c0`, then run `dual_imu_demo`. Watch both sensor streams. The demo pauses one sensor and checks that the other continues, then prints `DUAL_IMU PASS`. See the
[demo source](../../app/dual-imu-demo/src/main.rs).

An app with an optional IMU can use `device::imu()` on a
profile without an IMU binding. Keep the `imu` Cargo feature enabled and
handle `imu::DeviceError::Unsupported` from
`imu::stream::start()`.
The dual-IMU demo declares IMU as required, so the build rejects an unbound
profile. See [Required and optional devices](device-configuration.md#required-and-optional-devices).

## Verify the configured device

Inspect the resolved profile and build the intended image. Verify the registered resource and acquisition on the physical board, including invalid settings, missing devices and shutdown/reopening where applicable. Use [Testing and troubleshooting](testing.md) to select the appropriate isolation and hardware checks.
