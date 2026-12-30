# Build a Blinky application

Blink an LED, send state changes between threads, and observe an independent timed event using ordinary Rust. Build the same platform-free application on your computer, under an ESP32-S3 emulator, and on physical boards.

**Before you start:** [install the host tools and Cargo subcommand](getting-started.md). Complete the [target tool setup](firmware.md#prepare-ubuntu) before building the QEMU image. The host uses an LED mock. QEMU runs the ESP32-S3 firmware and native GPIO driver, so you can follow both steps without a physical board.

Every run uses the same application, shared messaging library and logging service. The difference is where hardware behavior is supplied.

| Environment | LED boundary | What the run establishes |
| --- | --- | --- |
| Linux or macOS | Explicit HAL mock | Portable Rust application, service and thread behavior on the native OS. |
| ESP32-S3 QEMU | Native NuttX USERLED and emulated GPIO registers | Target instructions, kernel scheduling, native device API and driver integration. |
| Freenove WROOM-1 | Same WROOM image, physical GPIO2 LED | Actual board boot, electrical output and timing. |
| Pico 2 W | Native NuttX USERLED backed by CYW43439 GPIO0 | The same Rust behavior over a different instruction set and device implementation. |
| CoreS3 | Native NuttX USERLED backed by AXP2101 | The same LED contract using an I²C power-management chip. |

The host mock replaces hardware at the HAL; QEMU runs the actual lower layers. The physical runs are the final electrical qualification.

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

From `app/blinky`, add the LED HAL, bounded messaging library, and logging service with the ordinary Rust `log` facade.

<!-- tutorial:blinky-add -->
```sh
cargo add led messaging logging log@0.4
```

Cargo finds the local dependencies in the NXRS workspace and updates `Cargo.toml` for you. The package also inherits the workspace edition and version. Cargo includes `version = "0.1.0"` in the generated entry. You can keep that requirement; the local path alone also selects the SDK crate. Here is the minimal equivalent manifest.

<!-- tutorial:blinky-manifest -->
```toml
[package]
name = "blinky"
edition.workspace = true
version.workspace = true

[dependencies]
led = { path = "../../hal/led" }
messaging = { path = "../../shared/messaging" }
logging = { path = "../../service/logging" }
log = "0.4"
```

- Cargo finds the local `led` package using the [workspace members](../../Cargo.toml) and writes its relative path automatically. The application imports `led` directly in Rust.
- NXRS discovers the HAL through the Cargo dependency graph. The selected profile supplies the device provider.
- The package name also supplies the default firmware command, `blinky`. For the default entry settings, see [application entry metadata](../../docs/build-system.md#configuration-and-ownership).

## 3. Write the application

Replace `src/main.rs` with the following program.

<!-- tutorial:blinky-source -->
```rust
use led::{DeviceError, Led};
use messaging::{bounded, Sender};
use std::{
    io::{self, Write},
    process::ExitCode,
    sync::mpsc::RecvTimeoutError,
    thread,
    time::{Duration, Instant},
};

const HALF_PERIOD: Duration = Duration::from_millis(500);
const HEARTBEAT: Duration = Duration::from_secs(1);
const TRANSITIONS: usize = 6;

#[derive(Clone, Copy)]
enum Event {
    LedChanged(bool),
}

fn main() -> ExitCode {
    // Reuse the process-wide logger if a flat NuttX application runs again.
    let _ = logging::install(log::LevelFilter::Info, |_, line| {
        let _ = io::stdout().lock().write_all(line.as_bytes());
    });

    let (events, inbox) = bounded(TRANSITIONS);
    let worker = match thread::Builder::new()
        .stack_size(4096)
        .spawn(move || blink(events))
    {
        Ok(worker) => worker,
        Err(error) => {
            log::error!("Worker start failed: {:?}", error.kind());
            return ExitCode::FAILURE;
        }
    };

    let mut deadline = Instant::now() + HEARTBEAT;
    loop {
        let now = Instant::now();
        if now >= deadline {
            log::info!("Timer");
            deadline = now + HEARTBEAT;
        }
        match inbox.wait(Some(deadline.saturating_duration_since(now))) {
            Ok(Event::LedChanged(true)) => log::info!("LED on"),
            Ok(Event::LedChanged(false)) => log::info!("LED off"),
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => break,
        }
    }

    match worker.join() {
        Ok(Ok(())) => ExitCode::SUCCESS,
        Ok(Err(error)) => {
            log::error!("Error: {error:?}");
            ExitCode::FAILURE
        }
        Err(_) => {
            log::error!("Worker panicked");
            ExitCode::FAILURE
        }
    }
}

fn blink(events: Sender<Event>) -> Result<(), DeviceError> {
    let mut leds = led::open()?;
    leds.supported().validate(0)?;
    let result = blink_sequence(&mut leds, &events);
    if result.is_err() && leds.set(0, false).is_err() {
        log::error!("LED cleanup failed");
    }
    result
}

fn blink_sequence(leds: &mut impl Led, events: &Sender<Event>) -> Result<(), DeviceError> {
    for _ in 0..TRANSITIONS / 2 {
        for on in [true, false] {
            leds.set(0, on)?;
            if events.send(Event::LedChanged(on)).is_err() {
                return leds.set(0, false);
            }
            thread::sleep(HALF_PERIOD);
        }
    }
    Ok(())
}
```

The blinky worker exclusively acquires the LED and performs three blinks. Each successful operation sends a typed `LedChanged` event to the application thread. Six queue slots cover the entire six-transition run. A closed consumer cancels the worker, which requests LED off before dropping the handle. The worker has an explicit 4 KiB stack and is joined before the application returns.

| Component | Responsibility |
| --- | --- |
| LED worker | Own the LED, perform I/O and block for 500 ms using the OS scheduler's timer. |
| Bounded inbox | Carry ordered, typed transitions to the single consumer. |
| Application thread | Block on the inbox with an independent one-second deadline and log events. |
| Logger | Format a bounded diagnostic line and deliver it to the example's terminal sink. |

The `wait(Some(...))` call wakes for a message, producer disconnect, or the timer deadline. No polling loop or additional timer worker is needed; embedded targets implement these standard-library waits using the operating system's hardware-backed timing facilities. The one-second timer and the LED transitions can arrive in either order when their deadlines coincide.

`log::info!` separates the message from its delivery mechanism. The example installs a low-rate terminal sink on the observing thread so both native and emulated runs have visible output. A flat NuttX image retains the installed logger across repeated commands. In production firmware, use `logging::init` with the profile's native RAM syslog path instead. The logging service filters by level and formats into a bounded buffer; no logger worker or unbounded log queue is added. A logging call may still take CPU time and formatting code has a flash cost. See the [LED API contract](../../hal/led/README.md) and [event communication](../../docs/concurrency-event-communication.md).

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
[INFO blinky] LED on
[INFO blinky] LED off
[INFO blinky] Timer
[INFO blinky] LED on
[INFO blinky] LED off
[INFO blinky] Timer
[INFO blinky] LED on
[INFO blinky] LED off
```

The program takes about three seconds and returns to the shell. LED transition messages appear in order after successful requests to the mock provider; timer messages may appear between them. Cargo discovers packages under `app/` automatically and shares the root workspace lockfile and build cache. Commit your application and the updated `Cargo.lock`.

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
[INFO blinky] LED on
[INFO blinky] LED off
[INFO blinky] Timer
[INFO blinky] LED on
[INFO blinky] LED off
[INFO blinky] Timer
[INFO blinky] LED on
[INFO blinky] LED off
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

The wireless firmware is needed for LED control even without joining a Wi-Fi network. The concurrent Pico build cross-linked with the native CYW43439 LED path. Its unpadded image is 423,888 bytes, including approximately 220 KiB of wireless-chip firmware and regulatory data. Visible blinking still requires physical verification. A conventional non-wireless Pico 2 has a different LED circuit and must use its own native board configuration.

### CoreS3 physical LED

The [CoreS3 LED profile](../../platform/nuttx/esp32s3/cores3/profiles/m5stack-cores3-blinky.toml) uses the same `led::open()` API on the red charge indicator. The board registers the native LED device, saves the previous indicator mode on open, and restores it on close. The green download-mode indicator belongs to the board's reset circuit.

From `app/blinky`, with the ESP32-S3 target tools prepared, build:

```sh
cargo nxrs build --target m5stack_cores3_blinky
```

Flash the generated `nuttx.bin` using the CoreS3 development-board procedure. The profile boots directly into Blinky, so it performs three on/off cycles automatically. The initial physical qualification confirmed visible red LED blinking and PMIC readback for each transition, with approximately 0.51 seconds between transitions. The previous firmware was restored. The opt-in binding also passes the native build and a host failure-injection test; the final hardware rerun is pending.

## 8. Measure the firmware footprint

How much flash does this design need? The table compares three builds of the checked-in Blinky example using the WROOM profile with the same NuttX configuration, command, 32 KiB entry stack, 4 KiB worker stack and six-transition workload. The C control uses native USERLED, a pthread, a condition variable, a fixed six-entry queue, and `puts` for preformatted terminal output. Both Rust builds use the same HAL and messaging library.

| WROOM build | Linked text + data | Unpadded `nuttx.bin` |
| --- | ---: | ---: |
| NuttX C control | 159,476 B | 212,608 B |
| Rust with `log` facade (default build) | 179,612 B | 214,868 B |
| Rust with preformatted terminal output | 178,512 B | 214,700 B |

The default Rust logging build adds 20,136 bytes of linked text and data over the C control, and 2,260 bytes to the unpadded flash image (1.1%). ESP32-S3 segment alignment accounts for the difference between those measures. The merged flash image is 4 MiB in all three cases, which includes unused padding. Size optimization is enabled by default, including cross-crate link-time optimization and compact ESP32-S3 inlining. Removing the logging facade saves another 1,100 linked bytes in this workload. The facade provides level filtering and selectable output.

These are matched build measurements using the pinned NuttX and target toolchain. All three images completed the same workload twice in QEMU. They show the cost of this specific combination of Rust runtime, HAL, messaging, and logging. Runtime RAM and stack high-water require separate measurements. The [C control and reproduction steps](../../tests/service-footprint/README.md#blinky-size-comparison) are available for repeating the comparison after toolchain updates.

## Where to go next

Change the half-period or loop count in your application, then rebuild and run it again. [Build a controller](controller.md) extends this simple LED access pattern with typed commands, completion replies and a worker lifecycle.

The [checked-in Blinky package](../examples/blinky/) contains the same Rust source and an equivalent manifest with a repository-relative SDK path. The tutorial tests exercise the same source with mock LEDs on the host and the native LED driver in QEMU. If you prefer a separate application repository, the [external application reference](../../docs/build-system.md#external-applications-and-package-boundaries) explains SDK selection and package paths.
