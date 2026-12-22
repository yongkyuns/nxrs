# Switch an IMU from I²C to SPI

Suppose a board revision moves the same BMI270 inertial sensor from I²C to SPI.
How does NXRS select the new Rust implementation without changing the application?
In this tutorial, build the same acquisition program twice, inspect the generated
types and dependencies, and run both images with a mock BMI270 in QEMU. Then
use the same composition mechanism to select a different IMU, the LSM6DSO,
and verify the four sensor and bus combinations on the host.

The build plan needs only the [host tools](getting-started.md) and Python 3
for inspecting the JSON. The execution
steps use the [ESP32-S3 QEMU setup on Ubuntu](firmware.md#prepare-ubuntu).
The fixture supplies the register/FIFO model and simulated interrupt below the
native NuttX bus drivers. The Rust chip driver and IMU HAL use their ordinary
firmware implementation and worker lifecycle. Electrical timing requires a
physical device test.

## Start with one application

The [IMU fixture](../../tests/nuttx-std/imu-qemu/src/main.rs) opens a named device,
receives normalized samples, and joins the acquisition session. This is the
portable call at the centre of its `open` function, with `sink` representing the
fixture's bounded event callback.

```rust,ignore
device::imu::primary_imu().open_default(sink)
```

The application uses the `Device` trait from `nxrs-imu` and the named accessor
from `nxrs-device`. The compiler knows the concrete type behind that accessor.
The profile supplies the I²C address or SPI mode and chip select.

## Change the profile input

The existing [DevKit QEMU profile](../../tests/profiles/esp32s3-devkit-imu-qemu.toml)
declares a BMI270 at I²C address `0x68` and a simulated rising-edge GPIO wake.
The relevant part of that profile selects the resource and sensor.

```toml
[resources.sensor_bus]
binding = "qemu_i2c"
frequency = 400000

[devices.imu]
compatible = "bosch,bmi270"
bus = "sensor_bus"
address = 0x68
wake = { kind = "interrupt", resource = "imu_irq" }
```

The [SPI overlay](../../tests/nuttx-std/imu-qemu/spi.overlay.toml) replaces the
device and bus resource. It retains the same compatible sensor, GPIO wake and
logical IMU alias.

```toml
remove-devices = ["imu"]
remove-resources = ["sensor_bus"]

[resources.sensor_spi]
binding = "qemu_spi"
frequency = 4_000_000

[devices.imu_spi]
compatible = "bosch,bmi270"
bus = "sensor_spi"
chip-select = 0
spi-mode = 3
wake = { kind = "interrupt", resource = "imu_irq" }

[aliases]
imu = "imu_spi"
```

The [driver binding declarations](../../driver/bmi270/bindings.toml) associate
`bosch,bmi270` on I²C with `Bmi270` and on SPI with `Bmi270Spi`. The resolver
validates the address, bus frequency and SPI mode against those declarations.
The [DevKit resource mapping](../../platform/nuttx/resources/esp32s3-devkit.toml)
maps the selected bus to a NuttX endpoint and enables its native character driver.
The QEMU fixture registers the emulated controller.

## Inspect the two build plans

From the NXRS checkout, use a shell on Linux or macOS. Define a helper for the
shared build command, then change only the overlay and output directory.

```sh
fixture=tests/nuttx-std/imu-qemu
mkdir -p target

build_imu() {
  cargo nxrs build --manifest-path "$fixture/Cargo.toml" \
    --target esp32s3_devkit_imu_qemu \
    --target-c-source "$fixture/bmi270_lower.c" "$@"
}

build_imu --dry-run --out target/imu-i2c > target/imu-i2c-plan.json
build_imu --dry-run --out target/imu-spi \
  --overlay "$fixture/spi.overlay.toml" > target/imu-spi-plan.json
```

The plan resolves the alias, resource and compatible driver. Read the relevant
parts of the JSON with this small Python command.

```sh
python3 - <<'PY'
import json

for bus in ("i2c", "spi"):
    with open(f"target/imu-{bus}-plan.json") as f:
        graph = json.load(f)["deployment"]["resolved-composition"]["graph"]
    sensor = graph["devices"][graph["aliases"]["imu"]]
    resource = graph["resources"][sensor["bus"]]
    print(graph["imu_implementation"], resource["device"], resource["frequency"])
PY
```

```text
Bmi270 /dev/i2c0 400000
Bmi270Spi /dev/spi2 4000000
```

## Build and inspect the generated implementation

After preparing the QEMU target tools, use the same helper to build both images.
Run each image in the next step and keep the two output directories for comparison.

```sh
build_imu --out target/imu-i2c
build_imu --out target/imu-spi --overlay "$fixture/spi.overlay.toml"

find target/imu-i2c/configuration -name imu_config.rs -exec cat {} \;
find target/imu-spi/configuration -name imu_config.rs -exec cat {} \;
```

The shared build generator emits a `declare_device!` invocation for each selected
device. Here are the significant arguments from the generated I²C and SPI
declarations, formatted across lines for readability.

```rust,ignore
// I²C build
declare_device!(
    PRIMARY_DEVICE, "imu",
    ::r#bmi270::Bmi270<resources::Bus, resources::Delay>,
    resources::I2cResource, resources::open_i2c,
    (resource::Config { path: "/dev/i2c0", frequency: 400000 }, 104),
    Some("/dev/gpio-sim-imu"), 16384, true
);
```

```rust,ignore
// SPI build
declare_device!(
    PRIMARY_DEVICE, "imu_spi",
    ::r#bmi270::Bmi270Spi<resources::Spi, resources::Delay>,
    resources::SpiResource, resources::open_spi,
    spi_resource::Config {
        path: "/dev/spi2", chip_select: 0, frequency: 4000000, mode: 3
    },
    Some("/dev/gpio-sim-imu"), 16384, true
);
```

Both files expose the same primary accessor.

```rust,ignore
pub fn r#primary_imu() -> &'static impl super::Device {
    &super::PRIMARY_DEVICE
}
```

The [checked-in factory macro](../../platform/src/nuttx/imu.rs) constructs a
typed `Instance` from the selected driver and resource adapter. Both concrete
BMI270 types implement the same [synchronous IMU contract](../../driver/peripheral/src/imu.rs).
The HAL adapts those operations to its acquisition session and returns portable
IMU events. Rust's generic types and opaque `impl Device` return type provide
compile-time polymorphism at the application boundary. A different profile
produces a different firmware image.

Compare `driver_features` in each `provider-selection.json` as well. The I²C
build enables `nxrs-device/bmi270` and `nxrs-device/i2c`. The SPI build enables
`nxrs-device/bmi270` and `nxrs-device/spi`. The same binding therefore determines
both the generated Rust type and the native dependency selection.

## Run the same sensor workload on both buses

Use the existing QEMU runner. The `--bus` argument declares the expected
result for verification. The already-built image selects the bus implementation.

```sh
source target/qemu-tools/environment.sh
python3 "$fixture/run.py" target/imu-i2c --bus i2c
python3 "$fixture/run.py" target/imu-spi --bus spi
grep -hE 'IMU_FIXTURE|IMU_QEMU PASS' \
  target/imu-i2c/console-0-i2c.log target/imu-spi/console-0-spi.log
```

The runner verifies the selected implementation and dependencies from the build
record, boots the firmware, and checks its reported bus endpoint. Each console
log should contain the corresponding line and the same pass report.

```text
IMU_FIXTURE bus=i2c path=/dev/i2c0
IMU_QEMU PASS samples=12 overflow=1 reopens=2
```

```text
IMU_FIXTURE bus=spi path=/dev/spi2
IMU_QEMU PASS samples=12 overflow=1 reopens=2
```

Both images exercise the same modelled sensor registers, FIFO measurements,
interrupt-driven acquisition, overflow reporting, cleanup and reopen. The fixture
checks physical units, sample sequences and nominal 100 Hz capture spacing.
This demonstrates the composition and driver logic before a physical board is
available.

## Change the IMU model

Suppose the next board revision uses an ST LSM6DSO in place of the Bosch BMI270.
The existing [DevKit IMU qualification profile](../../tests/profiles/esp32s3-devkit-imu-qualification.toml)
selects a BMI270 at address `0x68` on I²C. Use its
[LSM6DSO overlay](../../tests/nuttx-std/imu-qualification/overlays/lsm6dso.toml)
to replace the chip on the same bus.

```toml
[devices.imu]
compatible = "st,lsm6dso"
bus = "sensor_bus"
address = 0x6a

[devices.imu.wake]
kind = "periodic"
```

The [LSM6DSO binding](../../driver/lsm6dso/bindings.toml) selects `Lsm6dso`
and currently supports periodic FIFO acquisition. The overlay also selects the
chip's valid I²C address and retains the logical IMU name. The
[qualification application](../../tests/nuttx-std/imu-qualification/src/main.rs)
opens the device through `device::imu::primary_imu().open(CONFIG, sink)` for
both models. It receives the same `ImuSample` type in SI units. The driver's
supported sampling rates and measurement ranges determine the applied settings.

### Compare all four build plans

The QEMU register model above represents the BMI270. For the replacement chip,
use the physical qualification application's profile with `--dry-run` to inspect
the build plan without a board. The supplied overlays cover both chips and buses.

```sh
qualification=tests/nuttx-std/imu-qualification
mkdir -p target

plan_imu() {
  cargo nxrs build --manifest-path "$qualification/Cargo.toml" \
    --target esp32s3_devkit_imu_qualification --dry-run "$@"
}

plan_imu > target/bmi270-i2c-plan.json
for variant in bmi270-spi lsm6dso lsm6dso-spi; do
  plan_imu --overlay "$qualification/overlays/$variant.toml" \
    > "target/$variant-plan.json"
done

python3 - <<'PY'
import json

for variant in ("bmi270-i2c", "bmi270-spi", "lsm6dso", "lsm6dso-spi"):
    with open(f"target/{variant}-plan.json") as f:
        graph = json.load(f)["deployment"]["resolved-composition"]["graph"]
    sensor = graph["devices"][graph["aliases"]["imu"]]
    bus = graph["resources"][sensor["bus"]]
    print(graph["imu_implementation"], bus["device"], sensor["wake"]["kind"])
PY
```

```text
Bmi270 /dev/i2c0 interrupt
Bmi270Spi /dev/spi2 periodic
Lsm6dso /dev/i2c0 periodic
Lsm6dsoSpi /dev/spi2 periodic
```

Each plan supplies the corresponding chip driver and resource adapter type to
the same factory. For example, the I²C replacement produces
`Lsm6dso<resources::Bus>` in place of `Bmi270<resources::Bus, resources::Delay>`.
The SPI replacement produces `Lsm6dsoSpi<resources::Spi>`. The build selects the
`nxrs-device/lsm6dso` driver feature and the feature for the chosen bus. Both
drivers implement the shared IMU contract, so the application continues to use
`primary_imu()`.

### Check the generated types without hardware

Run the existing [profile-switch regression test](../../tools/build/tests/imu_profile_freshness.rs)
on macOS or Linux. It generates and compiles all four selections through the
production Rust factory, reusing the same Cargo output directory. With bus I/O
stubbed in the host fixture, it also checks the primary accessor and resolves a
requested 100–110 Hz rate range to an admissible sensor rate.

```sh
cargo test --locked -p nxrs-build --test imu_profile_freshness
```

The host test establishes static composition and configuration compatibility.
The LSM6DSO's register and FIFO behavior has its own
[driver tests](../../driver/lsm6dso/README.md). To run acquisition with either
model on a real board, follow the
[physical IMU qualification](../../tests/nuttx-std/imu-qualification/README.md)
for the controller, pins, wiring and sensor timing checks.
