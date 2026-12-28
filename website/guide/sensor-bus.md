# Switch an IMU from I²C to SPI

Suppose a board revision moves the same BMI270 inertial sensor from I²C to SPI.
How does NXRS select the new Rust implementation without changing the application?
In this tutorial, build the same acquisition program with four combinations of
sensor and bus, inspect the generated types and dependencies, and run each
image with a mock sensor in QEMU or the ESP-EMU WebAssembly emulator.

The build plan needs only the [host tools](getting-started.md) and Python 3
for inspecting the JSON. Follow the [ESP32-S3 QEMU host setup](../../docs/nuttx-qemu.md#prepare-the-host-tools)
for Linux, Apple Silicon macOS or Windows with WSL2. The fixture supplies the
register/FIFO models and simulated interrupt below the native NuttX bus
drivers. The Rust chip drivers and IMU HAL use their ordinary firmware
implementation and worker lifecycle. Electrical timing requires a physical
device test.

## Try recorded playback

Choose a sensor and bus, then select **Run firmware**. Each choice boots a
NuttX image built from the same Rust application. The plots show 20 seconds
of HAL measurements from the mock sensor's FIFO through the selected bus, at
100 Hz or 104 Hz. **Stop** ends the emulator so you can try another combination.

The BMI270 uploads an 8 KiB configuration image during [initialization](../../driver/bmi270/src/lib.rs).
Both buses require a short register synchronization interval. The reusable
[delay adapter](../../shared/delay/src/lib.rs) blocks the task during these
intervals. The [QEMU profile](../../tests/profiles/esp32s3-devkit-imu-qemu.toml)
uses a 1 ms scheduler tick, matching the CoreS3 profile. The upload uses larger
chunks within the existing bus adapter buffers to minimize the number of waits.

<!-- imu-demo -->

The [playback loop](../../tests/nuttx-std/imu-qemu/src/playback.rs) feeds batches
to the [shared bus fixture](../../tests/nuttx-std/imu-qemu/imu_bus.c). The
[BMI270](../../tests/nuttx-std/imu-qemu/bmi270_lower.c) and
[LSM6DSO](../../tests/nuttx-std/imu-qemu/lsm6dso_lower.c) models encode their
respective register and FIFO formats. Follow [Change the profile input](#change-the-profile-input)
and [Change the IMU model](#change-the-imu-model) to see how the corresponding
production drivers are selected. The [build instructions](../examples/imu-demo/README.md)
show how to reproduce the four interactive images.

## Start with one application

The [IMU fixture](../../tests/nuttx-std/imu-qemu/src/main.rs) opens a named device,
receives normalized samples, and joins the acquisition session. This is the
portable call at the centre of its `open` function, with `sink` representing the
fixture's bounded event callback.

```rust,ignore
device::imu().open(CONFIG, sink)
```

The application uses the `Device` trait from `nxrs-imu` and the default accessor
from `nxrs-device`. A single IMU is selected automatically. For multiple IMUs,
`[aliases] imu` chooses the default. The compiler knows the concrete type behind
that accessor.
The profile supplies the I²C address or SPI mode and chip select.
The shared application requests a 100–110 Hz sampling rate, ±4 g and ±2000 dps.
The HAL returns the applied settings for the selected device.

<figure class="architecture-art">
  <img class="theme-light" src="../../docs/assets/nxrs-imu-profile-ownership.svg" alt="The resolved profile supplies both typed Rust device bindings and NuttX Kconfig settings for the selected IMU, bus and readiness source. The application opens the same named device. The HAL owns acquisition, the chip driver owns its bus adapter, and the adapter opens the NuttX file handle. I²C and SPI have distinct NuttX upper-half drivers and fixture lower-half callbacks that reach the same selected sensor model.">
  <img class="theme-dark" src="../../docs/assets/nxrs-imu-profile-ownership-dark.svg" alt="The resolved profile supplies both typed Rust device bindings and NuttX Kconfig settings for the selected IMU, bus and readiness source. The application opens the same named device. The HAL owns acquisition, the chip driver owns its bus adapter, and the adapter opens the NuttX file handle. I²C and SPI have distinct NuttX upper-half drivers and fixture lower-half callbacks that reach the same selected sensor model.">
  <figcaption>Each build selects one chip, bus and wake source. The resolved profile lists devices, resources and aliases. The <a href="../../platform/nuttx/esp32s3/wroom/resources/esp32s3-devkit.toml">BSP resource mapping</a> derives both Rust endpoints and NuttX settings from it. For example, the I²C binding requires <code>CONFIG_I2C_DRIVER</code> and SPI requires <code>CONFIG_SPI_DRIVER</code> and <code>CONFIG_SPI_EXCHANGE</code>. The interrupt binding requires <code>CONFIG_DEV_GPIO</code>. The build verifies the effective <code>.config</code> after <code>olddefconfig</code>. In the demo <a href="../../tests/nuttx-std/imu-qemu/imu_bus.c">fixture lower halves</a> provide either I²C message transfers or SPI exchange and chip-select operations. A physical board registers hardware lower halves with pin settings from the selected profile. <a href="../../docs/assets/nxrs-imu-profile-ownership.svg">Open the system diagram</a>.</figcaption>
</figure>

## Change the profile input

The [DevKit IMU wiring](../../tests/profiles/esp32s3-devkit-imu.toml)
declares a BMI270 at I²C address `0x68` and a rising-edge GPIO wake. Both the
[physical qualification](../../tests/profiles/esp32s3-devkit-imu-qualification.toml)
and the [QEMU profile](../../tests/profiles/esp32s3-devkit-imu-qemu.toml) extend it.
Its [emulated bus overlay](../../tests/nuttx-std/imu-qemu/emulated-bus.overlay.toml)
replaces the bus and interrupt resources.

```toml
[resources.sensor_bus]
binding = "qemu_i2c"
frequency = 400000

[resources.imu_irq]
binding = "qemu_imu_irq"
```

To switch to SPI, first select the [physical SPI wiring](../../tests/nuttx-std/imu-qualification/overlays/bmi270-spi.toml).
Then apply the [QEMU SPI overlay](../../tests/nuttx-std/imu-qemu/spi.overlay.toml).
It replaces the SPI controller binding and keeps the modeled data-ready
interrupt for this acquisition test. The physical SPI wiring uses periodic wake.

```toml
remove-resources = ["sensor_bus"]

[resources.sensor_spi]
binding = "qemu_spi"
frequency = 4_000_000

[devices.imu_spi.wake]
kind = "interrupt"
resource = "imu_irq"
```

The [driver binding declarations](../../driver/bmi270/bindings.toml) associate
`bosch,bmi270` on I²C with `Bmi270` and on SPI with `Bmi270Spi`. The resolver
validates the address, bus frequency and SPI mode against those declarations.
The [DevKit resource mapping](../../platform/nuttx/esp32s3/wroom/resources/esp32s3-devkit.toml)
maps the selected bus to a NuttX endpoint and enables its native character driver.
The QEMU fixture registers the emulated controller.

## Inspect the two build plans

From the NXRS checkout, use a shell on Linux or macOS. Define a helper for the
shared build command, then change only the overlay and output directory.

```sh
fixture=tests/nuttx-std/imu-qemu
physical=tests/nuttx-std/imu-qualification/overlays
mkdir -p target

build_imu() {
  sensor=$1
  shift
  cargo nxrs build --manifest-path "$fixture/Cargo.toml" \
    --target esp32s3_devkit_imu_qemu \
    --target-c-source "$fixture/imu_bus.c" \
    --target-c-source "$fixture/${sensor}_lower.c" "$@"
}

build_imu bmi270 --dry-run --out target/imu-i2c > target/imu-i2c-plan.json
build_imu bmi270 --dry-run --out target/imu-spi \
  --overlay "$physical/bmi270-spi.toml" --overlay "$fixture/spi.overlay.toml" > target/imu-spi-plan.json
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

After preparing the QEMU target tools, use a dedicated shell with the build
environment active and the same helper to build both images.
Run each image in the next step and keep the two output directories for comparison.

```sh
source target/qemu-tools/environment.sh
build_imu bmi270 --out target/imu-i2c
build_imu bmi270 --out target/imu-spi --overlay "$physical/bmi270-spi.toml" --overlay "$fixture/spi.overlay.toml"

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
    Some("/dev/gpio-sim-imu"), true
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
    Some("/dev/gpio-sim-imu"), true
);
```

Both generated files expose the same default device reference.

```rust,ignore
pub fn r#primary_imu() -> &'static impl super::Device {
    &super::PRIMARY_DEVICE
}
```

The [generated device bindings](../../platform/device/src/lib.rs) re-export this function as
`device::imu()`. The [checked-in factory macro](../../platform/device/src/nuttx/imu.rs) constructs a
typed `Instance` from the selected driver and resource adapter. Both concrete
BMI270 types implement the same [synchronous IMU contract](../../driver/peripheral/src/imu.rs).
The HAL owns the acquisition worker stack and adapts those operations into
portable IMU events. Rust's generic types and opaque `impl Device` return type
provide compile-time polymorphism at the application boundary. A different profile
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
IMU_FIXTURE sensor=bmi270 bus=i2c path=/dev/i2c0
IMU_QEMU PASS samples=12 overflow=1 reopens=3
```

```text
IMU_FIXTURE sensor=bmi270 bus=spi path=/dev/spi2
IMU_QEMU PASS samples=12 overflow=1 reopens=3
```

Both images exercise the same modelled sensor registers, FIFO measurements,
interrupt-driven acquisition, overflow and source-progress fault reporting,
cleanup and reopen. The fixture checks physical units, sample sequences and
nominal 100 Hz capture spacing.
This demonstrates the composition and driver logic before a physical board is
available.

## Change the IMU model

Suppose the next board revision uses an ST LSM6DSO in place of the Bosch BMI270.
Apply the [physical LSM6DSO I²C overlay](../../tests/nuttx-std/imu-qualification/overlays/lsm6dso.toml)
to choose the chip and address. The [QEMU overlay](../../tests/nuttx-std/imu-qemu/lsm6dso.overlay.toml)
removes the emulated interrupt resource because this chip uses periodic wake.

For SPI, apply the [physical LSM6DSO SPI overlay](../../tests/nuttx-std/imu-qualification/overlays/lsm6dso-spi.toml)
followed by the [QEMU SPI overlay](../../tests/nuttx-std/imu-qemu/lsm6dso-spi.overlay.toml)
for the modeled controller. The [driver binding](../../driver/lsm6dso/bindings.toml)
selects the native implementation. Both buses use LSM6DSO's 104 Hz hardware
sampling rate when the application requests 100–110 Hz.

The build helper chooses the matching mock register/FIFO model as a target test
source. The profile and binding declarations independently select the production
chip driver, bus adapter, and wake mode.

### Compare all four build plans

Reuse the same helper and the two BMI270 plan files from earlier in the tutorial.

```sh
build_imu lsm6dso --dry-run --out target/imu-lsm6dso-i2c \
  --overlay "$physical/lsm6dso.toml" --overlay "$fixture/lsm6dso.overlay.toml" > target/imu-lsm6dso-i2c-plan.json
build_imu lsm6dso --dry-run --out target/imu-lsm6dso-spi \
  --overlay "$physical/lsm6dso-spi.toml" --overlay "$fixture/lsm6dso-spi.overlay.toml" > target/imu-lsm6dso-spi-plan.json

python3 - <<'PYCODE'
import json

for variant in ("i2c", "spi", "lsm6dso-i2c", "lsm6dso-spi"):
    with open(f"target/imu-{variant}-plan.json") as f:
        graph = json.load(f)["deployment"]["resolved-composition"]["graph"]
    sensor = graph["devices"][graph["aliases"]["imu"]]
    bus = graph["resources"][sensor["bus"]]
    print(graph["imu_implementation"], bus["device"], sensor["wake"]["kind"])
PYCODE
```

```text
Bmi270 /dev/i2c0 interrupt
Bmi270Spi /dev/spi2 interrupt
Lsm6dso /dev/i2c0 periodic
Lsm6dsoSpi /dev/spi2 periodic
```

The I²C replacement produces `Lsm6dso<resources::Bus>` in place of
`Bmi270<resources::Bus, resources::Delay>`. The SPI replacement produces
`Lsm6dsoSpi<resources::Spi>`. The build selects the `nxrs-device/lsm6dso`
driver feature and the chosen bus feature. The same `device::imu()` accessor
exposes both chips through the IMU HAL.

### Run the replacement sensor in QEMU

```sh
build_imu lsm6dso --out target/imu-lsm6dso-i2c \
  --overlay "$physical/lsm6dso.toml" --overlay "$fixture/lsm6dso.overlay.toml"
build_imu lsm6dso --out target/imu-lsm6dso-spi \
  --overlay "$physical/lsm6dso-spi.toml" --overlay "$fixture/lsm6dso-spi.overlay.toml"
python3 "$fixture/run.py" target/imu-lsm6dso-i2c --sensor lsm6dso --bus i2c
python3 "$fixture/run.py" target/imu-lsm6dso-spi --sensor lsm6dso --bus spi
```

```text
IMU_FIXTURE sensor=lsm6dso bus=i2c path=/dev/i2c0
IMU_RATE rate_millihz=104000
IMU_QEMU PASS samples=12 overflow=1 reopens=3
IMU_FIXTURE sensor=lsm6dso bus=spi path=/dev/spi2
IMU_RATE rate_millihz=104000
IMU_QEMU PASS samples=12 overflow=1 reopens=3
```

All four images exercise the production device and HAL paths, using the same
application, test workload, and normalized measurement checks. The BMI270
model verifies 100 Hz capture timestamps and GPIO readiness. The LSM6DSO model
supplies tagged FIFO words and verifies the periodic drain path at 104 Hz. The
current LSM6DSO driver reports reception timestamps, which a single FIFO burst
can share. Both models verify FIFO overflow, source-progress timeouts, stop,
join and reopen.

## Run the images in a browser

The ESP-EMU browser emulator executes these same ESP32-S3 flash images through
WebAssembly (Wasm), including the NuttX kernel and Rust application. The
[ESP-EMU UART clock repair](../../tests/browser/esp32s3-preemption/README.md#uart-repair)
is required for the pinned emulator release. The browser test can run on Linux,
macOS or Windows using Chromium. Build the images using the host setup above,
or copy the `nuttx/nuttx.merged.bin` and `provider-selection.json` files from
another computer or the QEMU CI artifacts.

Install Python Playwright and Chromium. Download the WebAssembly bundle from
[ESP-EMU 1.2.0](https://github.com/espressif/esp-emulator/releases/tag/v1.2.0),
and install Binaryen's `wasm-dis` and `wasm-as` on your PATH. From the repository
root, point `esp_pkg` at the extracted bundle's `www/pkg` directory.

```sh
python3 -m pip install playwright==1.57.0
python3 -m playwright install chromium
esp_pkg=/path/to/esp-emu-1.2.0-wasm/www/pkg
python3 tests/browser/esp32s3-preemption/patch_uart_clock.py \
  "$esp_pkg/esp_emu_bg.wasm" target/esp-emu-s3-uart.wasm

python3 "$fixture/browser.py" target/imu-i2c --sensor bmi270 --bus i2c \
  --glue "$esp_pkg/esp_emu.js" --wasm target/esp-emu-s3-uart.wasm
python3 "$fixture/browser.py" target/imu-spi --sensor bmi270 --bus spi \
  --glue "$esp_pkg/esp_emu.js" --wasm target/esp-emu-s3-uart.wasm
python3 "$fixture/browser.py" target/imu-lsm6dso-i2c --sensor lsm6dso --bus i2c \
  --glue "$esp_pkg/esp_emu.js" --wasm target/esp-emu-s3-uart.wasm
python3 "$fixture/browser.py" target/imu-lsm6dso-spi --sensor lsm6dso --bus spi \
  --glue "$esp_pkg/esp_emu.js" --wasm target/esp-emu-s3-uart.wasm
```

Each browser run checks the same firmware identity and shell results, and writes
`browser-results.json` with the firmware and emulator hashes. All four images
passed both native QEMU and Chromium on Apple Silicon macOS. On Windows, build
in x64 WSL2 or obtain the images from CI, then run the browser test in native
PowerShell. For example, with the UART repair already generated:

```powershell
$pkg = "C:/path/to/esp-emu-1.2.0-wasm/www/pkg"
python tests/nuttx-std/imu-qemu/browser.py target/imu-i2c --sensor bmi270 --bus i2c --glue "$pkg/esp_emu.js" --wasm target/esp-emu-s3-uart.wasm
```

Windows execution has yet to be measured on a Windows machine.

## Check the generated types without hardware

For a quicker compile-time check, the existing
[profile-switch regression test](../../tools/build/tests/imu_profile_freshness.rs)
compiles the four generated configurations on macOS or Linux without emulation.

```sh
cargo test --locked -p nxrs-build --test imu_profile_freshness
```

For actual board changes, follow the
[physical IMU qualification](../../tests/nuttx-std/imu-qualification/README.md)
to check controller setup, pins, wiring and sensor timing.
