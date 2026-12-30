# Build a Blinky application

Blink an LED using ordinary Rust and a hardware capability. You will create your own Cargo package, declare the LED it needs, and run the same source on your computer and an emulated embedded target. A compatible board profile can provide a physical LED.

**Before you start:** [install the host tools and Cargo subcommand](getting-started.md). Complete the [target tool setup](firmware.md#prepare-ubuntu) before building the QEMU image. The host uses an LED mock. QEMU runs the ESP32-S3 firmware and native GPIO driver, so you can follow both steps without a physical board.

## 1. Create your Cargo package

From the NXRS checkout, create an application under `app/`.

<!-- tutorial:blinky-create -->
```sh
cargo new app/blinky
```

```sh
cd app/blinky
```

Cargo creates `Cargo.toml` and `src/main.rs`, and registers the package in the NXRS Cargo workspace. You can work directly in `app/blinky` alongside the other applications.

## 2. Declare the LED dependency

From `app/blinky`, add the LED crate with Cargo.

<!-- tutorial:blinky-add -->
```sh
cargo add led
```

Cargo finds the dependency in the NXRS workspace and updates `Cargo.toml` for you. The package also inherits the workspace edition and version. Cargo includes `version = "0.1.0"` in the generated entry. You can keep that requirement; the local path alone also selects the SDK crate. Here is the minimal equivalent manifest.

<!-- tutorial:blinky-manifest -->
```toml
[package]
name = "blinky"
edition.workspace = true
version.workspace = true

[dependencies]
led = { path = "../../hal/led" }
```

- Cargo finds the local `led` package using the [workspace members](../../Cargo.toml) and writes its relative path automatically. The application imports `led` directly in Rust.
- NXRS discovers the HAL through the Cargo dependency graph. The selected profile supplies the device provider.
- The package name also supplies the default firmware command, `blinky`. For the default entry settings, see [application entry metadata](../../docs/build-system.md#configuration-and-ownership).

## 3. Write the application

Replace `src/main.rs` with the following program.

<!-- tutorial:blinky-source -->
```rust
use led::{DeviceError, Led};
use std::{thread, time::Duration};

fn main() -> Result<(), DeviceError> {
    let mut leds = led::open()?;
    leds.supported().validate(0)?;

    let result = blink(&mut leds);
    if result.is_err() {
        if let Err(error) = leds.set(0, false) {
            eprintln!("LED cleanup failed: {error:?}");
        }
    }
    result
}

fn blink(leds: &mut impl Led) -> Result<(), DeviceError> {
    let half_period = Duration::from_millis(500);

    for _ in 0..3 {
        leds.set(0, true)?;
        println!("LED on");
        thread::sleep(half_period);

        leds.set(0, false)?;
        println!("LED off");
        thread::sleep(half_period);
    }

    Ok(())
}
```

The application performs three blinks and returns with the LED off. If the selected profile has no LED provider, `led::open()` returns `DeviceError::Unsupported` and `main` propagates that error.

| Operation | Purpose |
| --- | --- |
| `led::open()` | Acquire exclusive control of the profile-selected LED set. |
| `leds.supported().validate(0)` | Check that logical LED index 0 exists before issuing commands. |
| `leds.set(0, true)` / `set(0, false)` | Request the logical on or off state through the capability. |
| `thread::sleep(half_period)` | Block the current thread for half a second. The OS can schedule other work while it waits. |

The period includes the time needed for the LED operation and the console output. The example uses one application thread and no additional worker. If an LED write fails, it attempts to request off and returns the original error. The [LED API contract](../../hal/led/README.md) explains resource acquisition and output-state limits.

## 4. Run on your computer

Select the mock LED for this host invocation.

<!-- tutorial:blinky-host -->
```sh
NXRS_PLATFORM=mock cargo run
```

In PowerShell, set `$env:NXRS_PLATFORM = 'mock'`, run `cargo run`, then clear the variable with `Remove-Item Env:NXRS_PLATFORM`.

After Cargo builds the package, expect:

<!-- tutorial:blinky-output -->
```text
LED on
LED off
LED on
LED off
LED on
LED off
```

The program takes about three seconds to blink and returns to the shell. These messages appear after successful LED requests to the simulated provider. Cargo discovers packages under `app/` automatically and shares the root workspace lockfile and build cache. Commit your application and the updated `Cargo.lock`.

## 5. Build and run the firmware

From `app/blinky`, run `cd ../..` to return to the NXRS checkout and prepare the [ESP32-S3 QEMU tools](firmware.md#prepare-ubuntu) on Ubuntu 24.04 x86-64. Then run `cd app/blinky` to build your application.

<!-- tutorial:blinky-build -->
```sh
cargo nxrs build --target wroom_blinky
```

The [WROOM Blinky profile](../../platform/nuttx/esp32s3/wroom/profiles/wroom-blinky.toml) selects the same native USERLED implementation for QEMU and the Freenove board. QEMU executes the Xtensa instructions, NuttX scheduler, VFS, USERLED driver and GPIO register operations. The application and its LED API are identical to the host run. Physical wiring and visible light still need a board.

The image is in the workspace’s `target/build/` directory. Boot it from `app/blinky`:

<!-- tutorial:blinky-qemu -->
```sh
(
  source ../../target/qemu-tools/environment.sh
  qemu-system-xtensa -nographic -machine esp32s3 -nic none -no-reboot -snapshot \
    -drive file=../../target/build/blinky-wroom_blinky/nuttx/nuttx.merged.bin,if=mtd,format=raw
)
```

Run the firmware command at the shell prompt:

```text
nsh> blinky
LED on
LED off
LED on
LED off
LED on
LED off
nsh> echo $?
0
```

Run `blinky` again to check that it releases the LED handle on exit. Exit QEMU with **Ctrl+A, then X**.

## 6. Run the same image on WROOM-1

Use the Freenove ESP32-S3-WROOM board with the active-high onboard GPIO2 LED. Connect its UART USB port. The same profile and merged image used in QEMU can be flashed on this board. The merged file contains flash-layout padding (4 MiB); the linked application and NuttX image occupy only part of it.

From `app/blinky`, run the normal development-board flash procedure using a development board with firmware and settings backed up if needed. Flashing the merged image replaces its first 4 MiB. Activate the target-tools Python environment from the firmware setup, set `PORT` to the UART serial device, and run:

```sh
source ../../target/tutorial-venv/bin/activate
esptool.py --chip esp32s3 --port "$PORT" write_flash 0x0 ../../target/build/blinky-wroom_blinky/nuttx/nuttx.merged.bin
```

Open the UART console at 115200 baud and enter `blinky`. The onboard LED should blink three times. The same native image ran successfully twice in QEMU; physical WROOM LED observation is pending. The GPIO2 wiring is documented in the [Freenove board guide](https://docs.freenove.com/projects/fnk0083/en/latest/fnk0083/codes/C/0_LED.html).

## 7. Run on Pico 2 W

The [Pico 2 W Blinky profile](../../platform/nuttx/rp2350/pico2w/profiles/pico2w-blinky.toml) uses the same native `led` contract. On this board the LED is connected to GPIO0 of the CYW43439 wireless chip. The native board code exposes that output through `/dev/userleds` and returns radio I/O failures to the HAL. [Raspberry Pi Pico 2 W datasheet](https://pip-assets.raspberrypi.com/categories/1088-raspberry-pi-pico-2-w/documents/RP-008304-DS-4-pico-2-w-datasheet.pdf).

With the [ARM target tools](pulse-controller.md#select-either-physical-board) prepared, inspect the profile and build the same application from `app/blinky`:

<!-- tutorial:blinky-board -->
```sh
cargo nxrs build --target pico2w_blinky --dry-run
```

Remove `--dry-run` to build the image. Identify the board in BOOTSEL mode and use its development-board flash procedure, for example:

```sh
picotool load -v -t elf ../../target/build/blinky-pico2w_blinky/nuttx/nuttx
picotool reboot
```

Open the USB serial console at 115200 baud. Bring the wireless interface up if it is down, then run the application:

```text
nsh> ifup wlan0
nsh> blinky
```

The wireless firmware is needed for LED control even without joining a Wi-Fi network. The Pico image has cross-linked with the native CYW43439 LED path; visible blinking on the board still requires physical verification. A conventional non-wireless Pico 2 has a different LED circuit and must use its own native board configuration.

### CoreS3 physical LED

The [CoreS3 LED profile](../../platform/nuttx/esp32s3/cores3/profiles/m5stack-cores3-blinky.toml) uses the same `led::open()` API on the red charge indicator. The board registers the native LED device, saves the previous indicator mode on open, and restores it on close. The green download-mode indicator belongs to the board's reset circuit.

From `app/blinky`, with the ESP32-S3 target tools prepared, build:

```sh
cargo nxrs build --target m5stack_cores3_blinky
```

Flash the generated `nuttx.bin` using the CoreS3 development-board procedure. The profile boots directly into Blinky, so it performs three on/off cycles automatically. The initial physical qualification confirmed visible red LED blinking and PMIC readback for each transition, with approximately 0.51 seconds between transitions. The previous firmware was restored. The opt-in binding also passes the native build and a host failure-injection test; the final hardware rerun is pending.

## Where to go next

Change the half-period or loop count in your application, then rebuild and run it again. [Build a controller](controller.md) extends this simple LED access pattern with typed commands, completion replies and a worker lifecycle.

The [checked-in Blinky package](../examples/blinky/) contains the same Rust source and an equivalent manifest with a repository-relative SDK path. The tutorial tests exercise the same source with mock LEDs on the host and the native LED driver in QEMU. If you prefer a separate application repository, the [external application reference](../../docs/build-system.md#external-applications-and-package-boundaries) explains SDK selection and package paths.
