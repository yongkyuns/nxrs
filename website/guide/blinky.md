# Build a Blinky application

Start with a single LED, then turn it into a small event-driven firmware application. Run it on your computer and in QEMU without hardware, then use the same concurrent program on an ESP32-S3 or Pico 2 W. The exercise shows how NXRS keeps application behavior independent of the selected device and operating system.

**Before you start:** [install the host tools and Cargo subcommand](getting-started.md). For the embedded steps, prepare the [target tools on Ubuntu](firmware.md#prepare-ubuntu). You can complete the host and QEMU exercises without a board.

## 1. Create your Cargo package

From the NXRS checkout, create an application under `app/`.

<!-- tutorial:blinky-create -->
```sh
cargo new app/blinky
```

```sh
cd app/blinky
```

Cargo creates `Cargo.toml` and `src/main.rs`. The workspace discovers the new package through its existing member pattern.

## 2. Declare the LED dependency

From `app/blinky`, add the LED HAL using ordinary Cargo.

<!-- tutorial:blinky-add-led -->
```sh
cargo add led
```

Cargo finds the local [workspace package](../../hal/led/) and writes the relative path into your manifest. Replace `src/main.rs` with this complete program.

<!-- tutorial:blinky-minimal-source -->
```rust
use led::{DeviceError, Led};
use std::{thread, time::Duration};

fn main() -> Result<(), DeviceError> {
    let mut leds = led::open()?;
    leds.set(0, true)?;
    println!("LED on");
    thread::sleep(Duration::from_millis(500));
    leds.set(0, false)?;
    println!("LED off");
    Ok(())
}
```

`led::open()` acquires the selected LED set exclusively. Logical index 0 identifies its first output. A missing binding returns `DeviceError::Unsupported`, and a competing owner returns `Busy`. Each write returns a result; the program prints a line only after a successful write. The handle is released when it goes out of scope.

The two `println!` calls make this first host test visible. The concurrent version uses the logging service instead. The 500 ms sleep blocks the calling thread through the operating system. This is appropriate for a simple output interval. Sensor acquisition uses readiness or a hardware notification instead.

<span id="4-run-on-your-computer"></span>

## 3. Run on your computer

Select the explicit mock provider for this invocation. It implements the same LED contract without requiring a physical LED.

<!-- tutorial:blinky-host -->
```sh
NXRS_PLATFORM=mock cargo run
```

In PowerShell, set `$env:NXRS_PLATFORM = 'mock'`, run `cargo run`, then clear the variable with `Remove-Item Env:NXRS_PLATFORM`.

Expected output:

<!-- tutorial:blinky-minimal-output -->
```text
LED on
LED off
```

The two lines appear about half a second apart, then the command exits successfully. The mock exercises the portable API and allows the application to run on the host. The messages report successful mock operations. Physical LED observation comes in the board steps.

<span id="3-write-the-application"></span>

## 4. Add event-driven concurrency

The next version keeps three blinks in a worker thread. The application thread receives the LED transitions through a bounded inbox and independently reports a one-second timer. This is a useful pattern for firmware that needs to do other work while a peripheral owner waits.

<figure class="architecture-art architecture-art--compact">
  <img src="../../docs/assets/nxrs-blinky-architecture.svg" alt="The Blinky worker owns the LED HAL and sends typed transitions through a six-slot inbox to the application thread, which also handles deadlines and logs. The selected binding reaches either a host mock or the native NuttX USERLED device." width="520" height="542" loading="lazy">
  <figcaption>The two threads share a typed channel. The native profile also supplies the board Kconfig.</figcaption>
</figure>

Add the bounded messaging library, logging service and Rust `log` facade.

<!-- tutorial:blinky-add -->
```sh
cargo add messaging logging log@0.4
```

Your manifest now has the following equivalent contents. Cargo may also include version requirements for local dependencies.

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

Replace `src/main.rs` with the concurrent version.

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

The worker owns the LED for its entire lifetime, with an explicit 4 KiB stack. It sends a `LedChanged(bool)` event after each successful write. Six slots reserve space for all six transitions in this finite example, so the worker can complete even when the consumer briefly falls behind. A closed receiver causes the worker to request LED off and return. The application joins the worker and reports its result.

<figure class="architecture-art architecture-art--compact">
  <img src="../../docs/assets/nxrs-blinky-timing.svg" alt="An illustrative three-second timeline showing six LED transitions at half-second intervals, independent timer deadlines at one and two seconds, and the application waiting on its inbox between wakeups." width="560" height="300" loading="lazy">
  <figcaption>Nominal timing. Each event can wake the waiting application; the deadline can also wake it without an event. Scheduling and I/O introduce timing variation.</figcaption>
</figure>

The application uses `Inbox::wait(Some(...))` as a single wait point for messages, disconnection and its next deadline. A timer is handled in task context using ordinary blocking waits. The two threads remain blocked between their respective wakeups. On the target, the OS supplies scheduling and hardware-backed timing. The timer and a transition can appear in either order when their deadlines coincide. The heartbeat schedules its next interval from the time it is handled. Phase-locked sampling requires a different timing contract.

The observer uses `log::info!` for diagnostics, with the existing logging service filtering by level and formatting into bounded storage. This example sends those low-rate lines to the console. Production firmware uses [native RAM logging and telemetry](logging-telemetry.md); synchronous terminal output can block and formatting costs flash space.

Run the same host command again:

```sh
NXRS_PLATFORM=mock cargo run
```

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

The program takes about three seconds and joins the worker before returning. The six transition messages must remain in order; timer output can be interleaved. Commit your application and the updated workspace `Cargo.lock`.

## 5. Build and run the firmware

From `app/blinky`, return to the NXRS checkout with `cd ../..` and prepare the [ESP32-S3 QEMU tools](firmware.md#prepare-ubuntu) on Ubuntu 24.04 x86-64. Keep the target-tools Python environment active and return to `app/blinky`.

The profile selects the hardware below the LED API. For example, these settings are part of the [WROOM Blinky profile](../../platform/nuttx/esp32s3/wroom/profiles/wroom-blinky.toml):

<!-- tutorial:blinky-profile -->
```toml
hal = { led = "nuttx" }

[kconfig.values]
USERLED = true
USERLED_LOWER = true
ESP32S3_DEVKIT_FREENOVE_USERLED = true
```

The build resolver discovers the LED HAL from the Cargo dependencies. The profile selects its common NuttX provider and enables the native board's USERLED driver. The application never needs to know the GPIO number, device path or board model. The other board profiles use the same HAL provider and different native device configuration.

Build the concurrent program:

<!-- tutorial:blinky-build -->
```sh
cargo nxrs build --target wroom_blinky
```

The [WROOM Blinky profile](../../platform/nuttx/esp32s3/wroom/profiles/wroom-blinky.toml) selects the same native USERLED implementation for QEMU and the Freenove board. QEMU executes the Xtensa instructions, NuttX scheduler, VFS, USERLED driver and GPIO register operations. The application and its LED API are identical to the host run. Physical wiring and visible light still need a board.

The package name supplies the shell command `blinky`. The image is in the workspace root’s `target/build/` directory. Boot it from `app/blinky`:

<!-- tutorial:blinky-qemu -->
```sh
(
  source ../../target/qemu-tools/environment.sh
  image=../../target/build/blinky-wroom_blinky/nuttx/nuttx.merged.bin
  qemu-system-xtensa -nographic -machine esp32s3 -nic none -no-reboot -snapshot \
    -drive "file=$image,if=mtd,format=raw"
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
image=../../target/build/blinky-wroom_blinky/nuttx/nuttx.merged.bin
esptool.py --chip esp32s3 --port "$PORT" write_flash 0x0 "$image"
```

Open the UART console at 115200 baud and enter `blinky`. The onboard LED should blink three times. The same native image ran successfully twice in QEMU; physical WROOM LED observation is pending. The GPIO2 wiring is documented in the [Freenove board guide](https://docs.freenove.com/projects/fnk0083/en/latest/fnk0083/codes/C/0_LED.html).

<span id="7-run-on-pico-2-w"></span>

## 7. Run on another board

### Pico 2 W

The [Pico 2 W Blinky profile](../../platform/nuttx/rp2350/pico2w/profiles/pico2w-blinky.toml) uses the same native `led` contract. On this board the LED is connected to GPIO0 of the CYW43439 wireless chip. The native board code exposes that output through `/dev/userleds` and returns radio I/O failures to the HAL. [Raspberry Pi Pico 2 W datasheet](https://pip-assets.raspberrypi.com/categories/1088-raspberry-pi-pico-2-w/documents/RP-008304-DS-4-pico-2-w-datasheet.pdf).

With the [ARM target tools](pulse-controller.md#select-either-physical-board) prepared, build the same application from `app/blinky`:

<!-- tutorial:blinky-board -->
```sh
cargo nxrs build --target pico2w_blinky
```

Identify the board in BOOTSEL mode and use its development-board flash procedure, for example:

```sh
picotool load -v -t elf ../../target/build/blinky-pico2w_blinky/nuttx/nuttx
picotool reboot
```

Open the USB serial console at 115200 baud. Bring the wireless interface up if it is down, then run the application:

```text
nsh> ifup wlan0
nsh> blinky
```

The wireless firmware is needed for LED control even without joining a Wi-Fi network. The concurrent Pico build passed target linking and ABI checks. Visible blinking still requires physical verification. A conventional non-wireless Pico 2 has a different LED circuit and must use its own native board configuration.

### CoreS3 physical LED

The [CoreS3 LED profile](../../platform/nuttx/esp32s3/cores3/profiles/m5stack-cores3-blinky.toml) uses the same `led::open()` API on the red charge indicator. The board registers the native LED device, saves the previous indicator mode on open, and restores it on close. The green download-mode indicator belongs to the board's reset circuit.

From `app/blinky`, with the ESP32-S3 target tools prepared, build:

<!-- tutorial:blinky-cores3 -->
```sh
cargo nxrs build --target m5stack_cores3_blinky
```

Use a development CoreS3 with its original image backed up. Enter [CoreS3 download mode](https://docs.m5stack.com/en/arduino/m5cores3/program), set `PORT` to its USB serial device and flash the simple-boot image at offset zero:

```sh
source ../../target/tutorial-venv/bin/activate
image=../../target/build/blinky-m5stack_cores3_blinky/nuttx/nuttx.bin
esptool.py --chip esp32s3 --port "$PORT" write_flash 0x0 "$image"
```

The profile boots directly into Blinky, so it performs three on/off cycles automatically. An earlier physical qualification confirmed visible red LED blinking and PMIC readback for each transition, with approximately 0.51 seconds between transitions. The current binding passes the native build and host failure-injection test; the latest physical rerun is pending.

| Execution environment | Device implementation | What it checks |
| --- | --- | --- |
| Host | Explicit LED mock | Application and portable API behavior |
| QEMU | NuttX USERLED, emulated GPIO | Target instructions, scheduling and native driver integration |
| WROOM-1 | NuttX USERLED, GPIO2 | Physical boot and visible LED |
| Pico 2 W | NuttX USERLED, CYW43439 GPIO0 | Same application on ARM and a different LED circuit |
| CoreS3 | NuttX USERLED, AXP2101 | Same application through an I²C power-management chip |

See the [emulation guide](emulation.md) for the test coverage at each boundary.

<span id="8-measure-the-firmware-footprint"></span>

## Firmware size

The matched WROOM build measures 179,612 bytes of linked code and data with size optimization enabled. See [Rust firmware footprint and incremental costs](../../docs/rust-std-overhead.md#wroom-blinky-footprint) for the native C comparison, breakdown of fixed and recurring costs, and the separate effects of image padding.

## Where to go next

Change the blink interval or number of transitions and run the program again. [Build a controller](controller.md) extends the design with typed commands, completion replies and a worker lifecycle.

The [checked-in Blinky package](../examples/blinky/) contains both source versions. Tutorial tests create a fresh package, execute the host examples, and boot the concurrent version in QEMU. The [external application reference](../../docs/build-system.md#external-applications-and-package-boundaries) explains how to use the SDK from a separate repository.
