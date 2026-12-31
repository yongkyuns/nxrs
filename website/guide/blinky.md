# Build a Blinky application

Start with a single LED, then turn it into a small event-driven firmware application. Run it on your computer and in QEMU without hardware, then use the same concurrent program on an ESP32-S3 or Pico 2 W. The exercise shows how NXRS keeps application behavior independent of the selected device and operating system.

**Before you start:** complete [Getting started](getting-started.md). For the embedded steps, follow [Building for NuttX](firmware.md) to prepare the target tools. You can run the host and QEMU exercises without a board.

## 1. Create your Cargo package

Return to the NXRS checkout and create a separate application under `app/`. This lets Cargo find the SDK capability crates as local workspace packages.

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

The two `println!` calls display the state changes on the host. The concurrent version uses the logging service instead. The 500 ms sleep blocks the calling thread through the operating system. This is appropriate for a simple output interval. Sensor acquisition uses readiness or a hardware notification instead.

<span id="4-run-on-your-computer"></span>

## 3. Run on your computer

Select the mock LED provider for this run. It implements the same LED contract without requiring a physical LED. In a Bash or Zsh shell, run:

<!-- tutorial:blinky-host -->
```sh
NXRS_PLATFORM=mock cargo run
```

For other shells, see [setting environment variables](getting-started.md#set-environment-variables).

Expected output:

<!-- tutorial:blinky-minimal-output -->
```text
LED on
LED off
```

The two lines appear about half a second apart, then the program returns to the shell. Each line confirms that the corresponding mock LED operation completed.

<span id="3-write-the-application"></span>

## 4. Add event-driven concurrency

The next version keeps three blinks in an LED worker. An independent periodic OS timer supplies heartbeat events through a timer producer. The application receives both event types through one blocking inbox. This is a useful pattern for firmware that needs to do other work while a peripheral owner waits.

<figure class="architecture-art architecture-art--compact">
  <img src="../../docs/assets/nxrs-blinky-architecture.svg" alt="The LED worker sends typed transitions and the timer producer sends native expiration events to the same eight-slot inbox. The application blocks once and dispatches either event. The LED HAL and native timer have their respective operating-system implementations." width="640" height="480" loading="lazy">
  <figcaption>The LED and native timer producers publish to one bounded inbox. The application uses an indefinite blocking wait.</figcaption>
</figure>

Add the bounded messaging library, the OS timer interface, the logging service and the Rust `log` facade.

<!-- tutorial:blinky-add -->
```sh
cargo add messaging logging log@0.4 os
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
os = { path = "../../os" }
```

Replace `src/main.rs` with the concurrent version.

<!-- tutorial:blinky-source -->
```rust
use led::{DeviceError, Led};
use messaging::{bounded, Sender};
use os::timer::PeriodicTimer;
use std::{
    io::{self, Write},
    process::ExitCode,
    thread,
    time::Duration,
};

const HALF_PERIOD: Duration = Duration::from_millis(500);
const HEARTBEAT: Duration = Duration::from_secs(1);
const TRANSITIONS: usize = 6;
const HEARTBEATS: usize = 2;

#[derive(Clone, Copy)]
enum Event {
    LedChanged(bool),
    Timer,
}

fn main() -> ExitCode {
    // Reuse the process-wide logger if a flat NuttX application runs again.
    let _ = logging::install(log::LevelFilter::Info, |_, line| {
        let _ = io::stdout().lock().write_all(line.as_bytes());
    });

    let leds = match led::open().and_then(|leds| {
        leds.supported().validate(0)?;
        Ok(leds)
    }) {
        Ok(leds) => leds,
        Err(error) => {
            log::error!("Error: {error:?}");
            return ExitCode::FAILURE;
        }
    };
    let timer = match PeriodicTimer::start(HEARTBEAT) {
        Ok(timer) => timer,
        Err(error) => {
            log::error!("Timer start failed: {:?}", error.kind());
            return ExitCode::FAILURE;
        }
    };

    let (events, inbox) = bounded(TRANSITIONS + HEARTBEATS);
    let timer_events = events.clone();
    let ticker = match thread::Builder::new()
        .stack_size(4096)
        .spawn(move || heartbeat(timer, timer_events))
    {
        Ok(ticker) => ticker,
        Err(error) => {
            log::error!("Timer worker start failed: {:?}", error.kind());
            return ExitCode::FAILURE;
        }
    };
    let worker = match thread::Builder::new()
        .stack_size(4096)
        .spawn(move || blink(leds, events))
    {
        Ok(worker) => worker,
        Err(error) => {
            drop(inbox);
            let _ = ticker.join();
            log::error!("LED worker start failed: {:?}", error.kind());
            return ExitCode::FAILURE;
        }
    };

    while let Ok(event) = inbox.wait(None) {
        match event {
            Event::LedChanged(true) => log::info!("LED on"),
            Event::LedChanged(false) => log::info!("LED off"),
            Event::Timer => log::info!("Timer"),
        }
    }

    let led_ok = match worker.join() {
        Ok(Ok(())) => true,
        Ok(Err(error)) => {
            log::error!("Error: {error:?}");
            false
        }
        Err(_) => {
            log::error!("LED worker panicked");
            false
        }
    };
    let timer_ok = match ticker.join() {
        Ok(Ok(())) => true,
        Ok(Err(error)) => {
            log::error!("Timer failed: {:?}", error.kind());
            false
        }
        Err(_) => {
            log::error!("Timer worker panicked");
            false
        }
    };
    if led_ok && timer_ok {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}

fn heartbeat(mut timer: PeriodicTimer, events: Sender<Event>) -> io::Result<()> {
    for _ in 0..HEARTBEATS {
        timer.wait()?;
        if events.send(Event::Timer).is_err() {
            break;
        }
    }
    Ok(())
}

fn blink(mut leds: impl Led, events: Sender<Event>) -> Result<(), DeviceError> {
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

The application acquires the LED and arms the operating system's periodic timer before starting either producer. The LED worker takes ownership of the LED and sends `LedChanged(bool)` after each successful write. The timer producer owns the timer and blocks inside `PeriodicTimer::wait()` until an expiration is signaled. It forwards that signal as `Event::Timer` from task context. Interrupt handling stays inside the operating system.

The timer has no hidden thread. A separate producer lets its native blocking wait run independently of the inbox and LED worker. Each producer reserves a 4 KiB worker stack. The eight-slot inbox can hold the six LED transitions and two timer notifications in this finite example. When both producers finish, their senders close, the application drains the remaining events and joins both workers. If startup fails after the timer worker starts, closing the inbox causes it to exit on its next expiration.

<figure class="architecture-art architecture-art--compact">
  <img src="../../docs/assets/nxrs-blinky-timing.svg" alt="At half-second intervals the LED worker sends transition events. The independent one-second OS timer supplies two timer events. Both wake the application from its blocking inbox." width="560" height="300" loading="lazy">
  <figcaption>Nominal timing. Both producers wake the same inbox. The OS maintains the periodic timer even when the application is handling another event.</figcaption>
</figure>

The application calls `inbox.wait(None)` at the top of its loop. Both event types arrive through the same channel. The Rust [periodic timer](../../os/src/timer.rs) wraps an actual native timer. NuttX and Linux use a timer descriptor, macOS uses a kernel event timer, and Windows uses a waitable timer. Delayed timer notifications may coalesce at the OS boundary, so the example does not use these notifications as an acquisition timestamp.

The observer uses `log::info!` for diagnostics, with the existing logging service filtering by level and formatting into bounded storage. This example sends those low-rate lines to the console. Production firmware uses [native RAM logging and telemetry](logging-telemetry.md); synchronous terminal output can block and formatting costs flash space.

Run the same host command again using your shell’s environment-variable syntax:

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

The program takes about three seconds and joins both workers before returning. Six LED transitions remain in order, with two independent timer notifications interleaved. Commit your application and the updated workspace `Cargo.lock`.

## 5. Build and run the firmware

From `app/blinky`, return to the NXRS checkout with `cd ../..` and prepare the [ESP32-S3 QEMU tools](firmware.md#prepare-ubuntu) on Ubuntu 24.04 x86-64. Keep the target-tools Python environment active and return to `app/blinky`.

The profile selects the hardware below the LED API. For example, these settings are part of the [WROOM Blinky profile](../../platform/nuttx/esp32s3/wroom/profiles/wroom-blinky.toml):

<!-- tutorial:blinky-profile -->
```toml
hal = { led = "nuttx", timer = "nuttx" }

[kconfig.values]
TIMER_FD = true
TIMER_FD_POLL = false
USERLED = true
USERLED_LOWER = true
ESP32S3_DEVKIT_FREENOVE_USERLED = true
```

The same application now selects the NuttX LED and OS timer providers. The profile enables native USERLED and timer descriptors. See [platform configuration](overview.md#platform-configuration) for how Cargo and profiles cooperate.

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

Open the UART console at 115200 baud and enter `blinky`. The onboard LED should blink three times. The GPIO2 wiring is documented in the [Freenove board guide](https://docs.freenove.com/projects/fnk0083/en/latest/fnk0083/codes/C/0_LED.html).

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

The wireless firmware is needed for LED control even without joining a Wi-Fi network. A conventional non-wireless Pico 2 has a different LED circuit and must use its own native board configuration.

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

The profile boots directly into Blinky. Watch the red indicator for three on/off cycles.

| Execution environment | Device implementation | What you can observe |
| --- | --- | --- |
| Host | Explicit LED mock | Application and portable API behavior |
| QEMU | NuttX USERLED, emulated GPIO | Target instructions, scheduling and native driver integration |
| WROOM-1 | NuttX USERLED, GPIO2 | Physical boot and visible LED |
| Pico 2 W | NuttX USERLED, CYW43439 GPIO0 | Same application on ARM and a different LED circuit |
| CoreS3 | NuttX USERLED, AXP2101 | Same application through an I²C power-management chip |

See the [emulation guide](emulation.md) for the purpose and limitations of each execution environment. Consult the [LED capability reference](../../hal/led/README.md#tests-and-evidence-limits) for board support and qualification details.

<span id="8-measure-the-firmware-footprint"></span>

## Firmware size

For the linked size and memory implications of this example, see [Rust firmware footprint and incremental costs](../../docs/rust-std-overhead.md#wroom-blinky-footprint).

## Where to go next

Change the blink interval or number of transitions and run the program again. [Run a worker with Rust threads](worker.md) explores bounded channels using only Rust `std`. Then [Build a controller](controller.md) extends the pattern with a capability output and completion replies.

The [checked-in Blinky package](../examples/blinky/) contains both source versions. The [external application reference](../../docs/build-system.md#external-applications-and-package-boundaries) explains how to use the SDK from a separate repository.
