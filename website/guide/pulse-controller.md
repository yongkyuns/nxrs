# Observe a PWM output

A successful PWM configuration tells you the driver accepted the request. To observe whether edges arrive, this controller configures one output and uses a GPIO input to watch it. You’ll begin with an explicit host mock, run the same source on NuttX in QEMU, then choose the ESP32-S3 WROOM or Raspberry Pi Pico 2 W profile for a wired test.

**Before you start:** run the [LED controller](controller.md) first. Target execution needs the tools in [Building for NuttX](firmware.md); the Pico additionally needs the ARM setup below. Run the commands from the NXRS checkout. Host examples use Bash or Zsh syntax for environment assignments; see [other shells](getting-started.md#set-environment-variables). Target build and flash steps use Bash in the Ubuntu tool environment.

The [pulse controller package](../examples/pulse-controller/) is the canonical application throughout this chapter. Its `pulse` capability combines output ownership with a managed observation stream using the existing PWM, GPIO and acquisition adapters. The two board profiles sense the PWM on the same pad, so this exercise needs no external sensor or jumper.

## Run and inspect on your host

<!-- tutorial:controller-host -->
```sh
NXRS_PLATFORM=mock cargo run --manifest-path website/examples/pulse-controller/Cargo.toml
```

After Cargo's build messages, the default sequence prints:

<!-- tutorial:controller-output -->
```text
ready: off
on: on (25 Hz, 25%)
status: on (25 Hz, 25%)
off: off
stopped: off
```

Startup acquires the pulse session and establishes stopped output. With no arguments, the entry point sends `on`, `status` and `off`, waits for each result, and then stops and joins the owner. `NXRS_PLATFORM=mock` selects a synthetic source for this run. Use the assignment for your shell.

Allow acquisition to run before inspecting its counters:

```sh
NXRS_PLATFORM=mock cargo run --manifest-path website/examples/pulse-controller/Cargo.toml -- on wait 300 stats off
```

`stats` prints `observed`, `rejected`, `processed`, `gaps`, `max_dispatch_us`, `last_interval_us`, `fault`, and `watchdog_fault`. The counts and times vary between runs. A successful observation run has `processed > 0`, consistent counts and both fault fields `none`, followed by `off: off` and `stopped: off`. The mock exercises delivery and ownership; its timer does not establish physical pulse accuracy.

| Command | Operation |
| --- | --- |
| `on` | Start the remembered waveform, initially 25 Hz at 25% duty |
| `set HZ DUTY` | Validate and start a waveform: 10–100 Hz, 1–99% duty |
| `off` | Stop output; already queued observations can still arrive |
| `status` | Report the last completed output request |
| `stats` | Report source accounting and application dispatch observations |
| `wait MS` | Pause the command client for 0–60000 ms while acquisition and the owner continue |
| `stop` | End submission, drain accepted work, stop acquisition and join; must be last |

For a persistent command session, append `-- --interactive` to the host command. Enter one command per `controller>` prompt. `stop`, end of input, malformed input and provider errors all reach explicit cleanup after successful startup. The console accepts LF or CRLF line endings and bounds each line to 128 bytes. A batch ends and cleans up when its last argument completes.

The state `on (25 Hz, 25%)` records a successful output request. It is not electrical readback. GPIO observations provide a separate activity signal. Their timestamps are captured when the source worker receives a notification, so `last_interval_us` measures task-context receipt spacing and `max_dispatch_us` measures receipt-to-owner dispatch delay. Neither measures ISR latency, electrical duty accuracy or every physical edge; native notifications can coalesce.

## Read the one source package

| File | Responsibility |
| --- | --- |
| [Cargo.toml](../examples/pulse-controller/Cargo.toml) | Ordinary dependencies, independent workspace and NuttX command metadata |
| [Cargo.lock](../examples/pulse-controller/Cargo.lock) | Dependencies pinned for the locked commands |
| [src/main.rs](../examples/pulse-controller/src/main.rs) | Console and batch input, completion reporting and cleanup on every exit path |
| [src/lib.rs](../examples/pulse-controller/src/lib.rs) | Typed commands, bounded admission, observation accounting and session lifetime |
| [src/supervision.rs](../examples/pulse-controller/src/supervision.rs) | Optional watchdog health, feed and shutdown policy on the existing owner |
| [tests/behaviour.rs](../examples/pulse-controller/tests/behaviour.rs) | Controlled session fixtures for overload, failure and joined cleanup |
| [Pulse capability](../../hal/pulse/README.md) | Portable waveform, observation and shutdown contracts |

The manifest requires the `pulse` capability and registers `controller` as both the binary and NSH command. The profile supplies the provider and native endpoints; application source contains no board paths or platform branches. The package is a standalone Cargo workspace. An external product can use the same ordinary dependency arrangement described in [the build-system guide](profiles.md#build-workflow-keep-an-application-outside-the-sdk).

The following short excerpts are checked against the linked library. Keep the complete canonical files when adapting the application.

### Define commands and state

<!-- tutorial:controller-commands -->
```rust
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Command {
    On,
    Off,
    Set(Waveform),
    Status,
    Stats,
}

/// Last successfully requested output state, not electrical readback.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    Off,
    Running(Waveform),
    Unknown(Error),
}
```

A failed operation sets `Unknown(error)`: failure can follow a partial device effect. A retained acquisition fault prevents restarting the output. `status` reports the stored request state; `stats` exposes the source's independently retained fault even when a fault event could not enter the full inbox.

### Own commands and observations together

<!-- tutorial:controller-start -->
```rust
let (sender, incoming) = mpsc::sync_channel(INBOX_CAPACITY);
let commands = Arc::new(sender);
let source = Arc::downgrade(&commands);
let session = open(Box::new(move |event| {
    source
        .upgrade()
        .is_some_and(|sender| sender.try_send(Message::Source(event)).is_ok())
}))
.map_err(StartError::Device)?;
```

This is the shared admission setup inside `Controller::start_with_watchdog`; `Controller::start(pulse::open)` selects the same lifetime without supervision. The controller has one persistent sender and one owner thread. Commands and source observations share 16 waiting slots. The source callback runs in acquisition task context, attempts one nonblocking admission and returns its result. It holds a weak reference so it cannot keep its own receiving owner alive after the controller closes admission. GPIO interrupt handling stays inside the native driver and HAL readiness path.

<figure class="architecture-art architecture-art--detail">
  <img src="../../docs/assets/nxrs-pulse-controller-command.svg" alt="Commands and task-context pulse observations enter one bounded inbox. Command tickets report handling completion. Stop closes persistent admission, drains accepted work, shuts down acquisition and joins the owner, retaining cleanup errors." loading="lazy">
  <figcaption>The same owner handles commands and observations. Admission, command completion and joined source shutdown are distinct events. <a href="../../docs/assets/nxrs-pulse-controller-command.svg">Open SVG</a>.</figcaption>
</figure>

### Separate admission from completion

<!-- tutorial:controller-admit -->
```rust
pub fn try_command(&self, command: Command) -> Result<Ticket, SubmitError> {
    let (reply, completion) = mpsc::sync_channel(1);
    match self
        .commands
        .try_send(Message::Command(Request { command, reply }))
    {
        Ok(()) => Ok(Ticket(completion)),
        Err(TrySendError::Full(Message::Command(request))) => {
            Err(SubmitError::Full(request.command))
        }
        Err(TrySendError::Disconnected(Message::Command(request))) => {
            Err(SubmitError::Disconnected(request.command))
        }
        _ => unreachable!("only the submitted command can be returned"),
    }
}
```

`Ok(ticket)` means the request entered the inbox. `ticket.wait()` waits for the owner and returns its completed status or device error. `Full(command)` and `Disconnected(command)` return an unadmitted command to the caller. The CLI submits one command at a time. To exercise saturation, use the controlled inbox tests.

The source makes one admission attempt per observation. A rejected edge increments `rejected`; skipped source sequence numbers become application `gaps`. At a snapshot, some accepted observations can still be queued or in flight, so `observed - rejected` can exceed `processed`. These counters describe delivered notifications, not missed electrical pulses. Completion tickets have one result slot, and discarded tickets cannot block the owner. Consume or discard tickets promptly: inbox capacity alone does not bound memory retained by callers.

### Close admission and join

<!-- tutorial:controller-stop -->
```rust
/// Close admission, drain accepted commands/observations, stop acquisition,
/// and join. Native operations must return; this is not a hard time bound.
pub fn stop(self) -> thread::Result<Stopped> {
    drop(self.commands);
    self.worker.join()
}
```

Dropping the persistent sender lets the owner drain admitted work and observe disconnection. It then stops output, requests cancellation, joins acquisition and returns `Stopped`. Check the outer join result, `Stopped::shutdown` and `Stopped::watchdog`. A failed pulse shutdown leaves the final state unknown. A retained source fault also makes shutdown return an error even when cleanup completed, so that error alone does not describe which cleanup step failed. Native cleanup uncertainty can keep resources quarantined until reboot. There is no extra stop message requiring an inbox slot and no hard shutdown deadline for native operations.

Call `stop` explicitly. Dropping the controller closes admission and detaches its standard-library join handle, so the caller has not observed cleanup completion. The entry point collects input or command failures, performs explicit shutdown, and only then reports errors and exits with status 1.

## Run the same application on NuttX/QEMU

The [QEMU profile](../../tests/profiles/esp32s3-qemu-pulse-mock.toml) extends `esp32s3-qemu-mock` and explicitly binds `pulse` to `mock`.

<!-- tutorial:controller-build -->
```sh
cargo nxrs build --manifest-path website/examples/pulse-controller/Cargo.toml --target esp32s3_qemu_pulse_mock
```

<!-- tutorial:controller-qemu -->
```sh
(
  source target/qemu-tools/environment.sh
  qemu-system-xtensa -nographic -machine esp32s3 -nic none -no-reboot -snapshot \
    -drive file=target/build/controller-esp32s3_qemu_pulse_mock/nuttx/nuttx.merged.bin,if=mtd,format=raw
)
```

At `nsh>`, run `controller`, then `echo $?`; require the default output above and status `0`. Run `controller on wait 300 stats off` to observe acquisition, then `controller` again in the same boot. Exit QEMU with **Ctrl+A, then X**. Keep the emulator environment in the shown subshell so it does not affect subsequent host builds.

This checks the application, Rust threads/channels and NuttX integration using synthetic pulses. Physical PWM/GPIO operation requires the board run below.

## Select either physical board

Choose the board profile that matches your hardware. Both implement the same pulse capability through native PWM and GPIO resources.

On Ubuntu, add the pinned ARM Rust toolchain and GNU ARM/newlib packages before building Pico 2 W:

```sh
rustup toolchain install nightly-2026-11-26 --profile minimal --component rust-src
sudo apt-get install -y gcc-arm-none-eabi binutils-arm-none-eabi libnewlib-arm-none-eabi
```

| Board | Profile | PWM endpoint | Rising-edge input | Shared pad | Source stack request |
| --- | --- | --- | --- | --- | --- |
| ESP32-S3 WROOM | [`wroom-pulse`](../../platform/nuttx/esp32s3/wroom/profiles/wroom-pulse.toml) | `/dev/pwm0` | `/dev/gpio2` | GPIO14 | 2048 bytes |
| Raspberry Pi Pico 2 W | [`pico2w-pulse`](../../platform/nuttx/rp2350/pico2w/profiles/pico2w-pulse.toml) | `/dev/pwm7` | `/dev/gpio14` | GP14 | 2048 bytes |

The profile selects the PWM output and GPIO interrupt independently. On WROOM,
the input explicitly observes the PWM output on the same pad. The BSP derives
the native paths and enables pad readback.

```toml
[resources.pwm]
binding = "pwm0"
kconfig = { ESPRESSIF_LEDC_CHANNEL0_PIN = 14 }

[resources.gpio]
binding = "gpio_irq"
kconfig = { ESP32S3_DEVKIT_GPIO_IRQ_PIN = 14 }
readback-of = "pwm"

[pulse]
pwm = "pwm"
input = "gpio"
```

The Pico profile selects its own PWM and fixed GPIO14 input bindings. The same
pulse HAL consumes both resolved endpoints.

The WROOM profile inherits the `ARCH_CHIP_ESP32S3WROOM2N16R8V` module selection and a 16 MiB flash configuration. Confirm that the module marking and flash capacity match before using this profile.

Select one profile and use the same inspection/build sequence:

```sh
profile=wroom-pulse
cargo nxrs profile --platform "$profile" --manifest-path website/examples/pulse-controller/Cargo.toml
cargo nxrs config check --manifest-path website/examples/pulse-controller/Cargo.toml --profile "$profile"
cargo nxrs build --manifest-path website/examples/pulse-controller/Cargo.toml --target "profile_$profile" --out "target/controller-$profile"
sha256sum "target/controller-$profile/nuttx/nuttx" "target/controller-$profile/nuttx/nuttx.bin"
```

For Pico 2 W, set `profile=pico2w-pulse`. The profile inspection identifies the native endpoints and the build produces the firmware for the selected board.

Use a development board with its original firmware and settings backed up. Activate the Python target-tool environment from the firmware setup. The WROOM uses the simple-boot image. Enter ESP32-S3 download mode, replace `PORT` with its serial port, then flash the image from the WROOM build:

```sh
esptool.py --chip esp32s3 --port PORT write_flash 0x0 target/controller-wroom-pulse/nuttx/nuttx.bin
```

For Pico 2 W, enter BOOTSEL mode and replace `SERIAL` with the intended board's chip serial. The ELF has no filename extension, so specify its type:

```sh
picotool load -v -t elf target/controller-pico2w-pulse/nuttx/nuttx --ser SERIAL
picotool verify -t elf target/controller-pico2w-pulse/nuttx/nuttx --ser SERIAL
```

Restart the board and open its serial console at 115200 baud.

<span id="run-the-serial-acceptance-checks"></span>

### Observe pulses on the board

At the NuttX shell, run the same sequence used on the host and in QEMU:

```text
nsh> controller on wait 300 stats off
nsh> controller set 25 50 wait 300 stats
nsh> echo $?
0
```

Inspect the observation counters and check that the reported faults are `none`. The first run requests the default 25 Hz waveform and the second changes the duty cycle to 50%. Each invocation ends with stopped output. Use an oscilloscope or logic analyzer if you need to measure the actual electrical frequency, duty cycle and stop level.

The [peripheral qualification reference](../../tests/nuttx-std/peripherals/README.md#pulse-controller-qualification) covers automated serial checks.

### Watchdog behavior

The application's `--watchdog MS` option admits 1000–60000 ms, and the selected watchdog must also support the requested timeout. The pinned Pico 2 W driver accepts at most 16777 ms. It arms the existing runtime watchdog on the controller owner, which wakes every 100 ms to assess health and feed. While output runs, health requires recent source progress within two requested periods plus 250 ms; repeating `on` or `set` does not extend that grace. Off and healthy is a valid idle state.

A retained source fault, stalled observations or watchdog error stops feeding. Normal shutdown disarms only after pulse shutdown succeeds; a retained terminal source fault deliberately leaves the watchdog armed even after cleanup completes. Watchdog arm failure can also leave hardware armed under the existing HAL contract. After an unexpected reboot, capture `controller --reset-cause` and the previous transcript before restarting the trial. Host/QEMU mocks have no watchdog or reset-cause provider and explicitly reject those options.

Restore the saved firmware when you finish the board exercise.

<span id="check-failures-and-source-drift"></span>

## Exercise failure and shutdown paths

<!-- tutorial:controller-test -->
```sh
NXRS_PLATFORM=mock cargo test --manifest-path website/examples/pulse-controller/Cargo.toml
```

Controlled session fixtures cover full admission, dropped replies, retained faults under saturation, failed output changes, failed shutdown and repeated lifetimes. The console tests cover bounded lines. To run the host scenarios with [your Python executable](getting-started.md#python-and-multiline-commands), use:

```sh
python3 website/tests/pulse_controller_example.py
```

Add `--target` after preparing the QEMU tools to build and boot the same package. For the connected-board checks, use the [serial runner instructions](../../tests/nuttx-std/peripherals/README.md#run-the-serial-acceptance-checks).

<span id="recorded-board-results"></span>

See the [pulse HAL contract](../../hal/pulse/README.md) and [recorded board results](../../tests/nuttx-std/peripherals/README.md#integrated-controller-results) when adapting the controller to your application.
