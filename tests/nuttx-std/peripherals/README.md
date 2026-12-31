# WROOM and Pico 2 W peripheral qualification

The same qualification command also runs in the native NuttX SIM CI job
(`python3 tests/nuttx-std/peripherals/sim.py --build-dir <output>`). It uses
NuttX's RTC and GPIO, ADC/PWM/watchdog lower halves defined in the fixture, and
a RAM-backed MTD partition through the production HAL. The runner executes each
case twice in one kernel, including GPIO interrupt reopen and modeled ADC
values, and checks exact results, zero exit status and stable warm heap use.
The simulated IRQ input follows an explicitly driven output. A new rising
edge is generated only after the worker has observed the previous level.
RTC readings are checked against the elapsed monotonic time of each read,
including when a host scheduler delays the guest.

SIM verifies API behavior and reopen; physical timing, watchdog reset cause
and retention across real power removal require the board procedure below.

```sh
cargo nxrs build --manifest-path tests/nuttx-std/peripherals/Cargo.toml \
  --target esp32s3_peripherals
cargo nxrs build --manifest-path tests/nuttx-std/peripherals/Cargo.toml \
  --target pico2w_peripherals
```

Use the dedicated qualification image for the board under test. The WROOM
profile reserves 64 KiB at flash offset `0xf00000`, above the WROOM MCUboot slots
and configuration partition. The Pico 2 W profile reserves its last 64 KiB at
`0x3f0000`. Back up existing firmware before flashing the qualification image. Run
`peripheral_qualification` from NSH and check for `RTC PASS`, `WATCHDOG PASS`, and
`FLASH PASS`.

The fixture sets the RTC and reads both the device and OS wall clocks. It arms,
feeds and disarms the runtime watchdog. It verifies aligned program and
sector-local erase, neighboring-sector preservation, cached read coherency and
persistence across descriptor reopen.

Run `peripheral_qualification expire` to arm the main watchdog for three seconds
and stop feeding it. Wait for NSH to return after the reset, then run
`peripheral_qualification cause` and check for `RESET CAUSE MainWatchdog`.
Time retention across power cycles is a separate test.

On the Pico 2 W, run `peripheral_qualification flash-reset-write` to write a
pattern to the scratch partition and arm the watchdog. After USB re-enumerates,
run `peripheral_qualification flash-reset-check` to verify the pattern, the
erased bytes sampled in the neighboring sector, and the reset cause, then
erase the test pattern.

## GPIO, PWM and ADC

These are the endpoints selected by the qualification images. Disconnect USB
power before adding or moving a jumper.

| Board | GPIO output | Rising-edge input | PWM output | ADC |
| --- | --- | --- | --- | --- |
| WROOM | GPIO15, `/dev/gpio0` | GPIO14, `/dev/gpio2` | GPIO14, `/dev/pwm0` | GPIO1 and GPIO2, `/dev/adc0` |
| Pico 2 W | GP6 (pin 9), `/dev/gpio6` | GP14 (pin 19), `/dev/gpio14` | GP14 (pin 19), `/dev/pwm7` | On-chip temperature, `/dev/adc0` |

- Run `peripheral_qualification io <gpio-output> <pwm-output>` without a jumper
  to check the output controls.
- On WROOM, run `peripheral_qualification gpio-readback /dev/gpio0` without a
  jumper to verify that the GPIO15 pad follows high and low writes.
- Connect GPIO output to the edge input, then run
  `peripheral_qualification gpio-loop <gpio-output> <edge-input>`.
- For PWM, remove the jumper. Run
  `peripheral_qualification pwm-loop /dev/pwm0 /dev/gpio2` on WROOM or
  `peripheral_qualification pwm-loop /dev/pwm7 /dev/gpio14` on Pico 2 W.
  Both boards sense the driven pad. The WROOM profile opts into LEDC GPIO
  readback to keep input and interrupt sensing enabled. The fixture times six
  rising-edge notifications, estimates duty before and after a duty update,
  and checks that the input stays steady after stop.
- On WROOM, run `peripheral_qualification adc-scan /dev/adc0 0 1` without
  wiring to verify channel order, replacement of an unread result on retrigger,
  and nonblocking reads of an empty FIFO. For a voltage reference check, run
  `peripheral_qualification adc /dev/adc0 trigger` with GPIO1 connected first
  to board ground and then to a measured 1 V source sharing board ground. The
  command reports channel 0 in millivolts. On Pico 2 W, run
  `peripheral_qualification adc /dev/adc0` to read the streaming on-chip
  temperature channel in driver-native units.

## Physical results

The WROOM passed the RTC, watchdog and flash checks. On expiry the ROM reported
`TG0WDT_SYS_RST` and the Rust API reported `MainWatchdog` on the same boot.
GPIO15 matched all 128 high and low writes across four opens. The two-channel
ADC fixture verified 192 triggers across three opens, including 96 complete
scans, with no stale channel records.
Three PWM runs each delivered six rising edges to the GPIO worker. The worker
observed 39–40 ms periods, estimated duty at 25% and 47% for the requested 25%
and 50%, and observed a steady pad after stop. The full 16 MiB flash was
independently verified before installation and after restoration.

The single-core, signed `home-cam` startup profile on WROOM adopted and
disarmed its inherited RTC watchdog and remained at commissioning for
190 seconds, past the 180-second budget. A signed trial confirmed after
delivering video over mutual TLS. The gateway decoded 111 frames in the
first 12-second sample and another 99 after the watchdog deadline. Primary
flash readback matched the trial image and verified its confirmation flag.

Stalled trials reverted to the signed baseline and reached commissioning
249.5 s and 145.3 s after initial boot with watchdog budgets of 180 s and
70 s, respectively. Those USB-observed times include reboot and commissioning.
A follow-up with USB serial closed attributed the reset to the RTC watchdog.
See the [firmware update qualification](../../../docs/firmware-updates.md)
for the reset-cause evidence. The original 16 MiB flash was restored and
verified after each run.

In the earlier Pico 2 W campaign, RTC, watchdog and flash passed. Intentional
watchdog expiry reported `MainWatchdog` after reboot. The ADC returned a sample
on the on-chip temperature channel. Three no-jumper PWM runs each delivered
six rising edges to the GPIO worker. The worker observed 39–40 ms periods for
the requested 25 Hz. Task-context level samples estimated 25% and 47% duty for
the requested 25% and 50%, and the pad stayed steady after stop. The 4 MiB
flash was independently verified before installation and after restoration.

After BOOTSEL recovery, the restored Pico firmware completed two software
BOOTSEL entry and reboot cycles. A repeat with the peripheral qualification
image delivered all 18 expected GPIO notifications across three no-jumper PWM
runs, with 39–40 ms between notifications. The original 4 MiB flash was
independently verified after restoration, and the board returned to NSH.

In three Pico 2 W watchdog reset trials, NSH set a distinct UTC time and
read it again after USB re-enumerated. The wall clock advanced 15 seconds
in each trial over 15.77–15.88 seconds of host time, and `boot::reset_cause()`
reported `MainWatchdog` each time. The original 4 MiB flash was restored and
verified. Retention across removal of board power is still unverified.

Three Pico 2 W flash trials each preserved the 256 programmed bytes and the
256 erased bytes sampled in the neighboring sector through watchdog expiry.
The fixture verified the reset cause on the same reboot and erased its test
pattern. The original 4 MiB flash was restored and verified. These resets
followed completed writes.

The separate GPIO output-to-input jumper checks and the ADC reference-voltage
check remain pending physical wiring.


## Pulse controller qualification

Follow the [PWM controller tutorial](../../../website/guide/pulse-controller.md) to build and install the application. Keep the source revision, resolved configuration, image identity and console transcript with each board run. The [pulse HAL reference](../../../hal/pulse/README.md#provider-boundary) records its worker stack measurements.

### Run the serial acceptance checks

Close other programs using the board's console. From the NXRS checkout on the connected computer, install the serial dependency and find the actual port. Use [your Python command](../../../website/guide/getting-started.md#python-and-multiline-commands):

```sh
python3 -m pip install pyserial==3.5
python3 -m serial.tools.list_ports
```

Use the controller runner with that port and the complete build directory from the selected profile. Replace `/dev/ttyACM0` with the listed port, such as `/dev/ttyUSB0`, `/dev/cu.usbmodem...` or `COM5`, and use `target/controller-pico2w-pulse` for the Pico build:

```sh
python3 website/tests/pulse_controller_example.py --serial-port /dev/ttyACM0 --build-dir target/controller-wroom-pulse --repeat 10
```

Serial mode runs against an already installed image and needs Python 3.11 or newer plus pyserial; it does not invoke Cargo or a cross compiler. The build directory can be copied from the build machine or extracted from a CI artifact. Keep its relative layout and the JSON, configuration, hash and provenance records beside `nuttx/nuttx` and `nuttx/nuttx.bin`. The runner checks the controller package, hardware pulse binding, coherent configuration and ABI receipts, and candidate image hashes before opening the port. It opens at 115200 baud with DTR and RTS disabled, synchronizes with NSH, and checks a fresh `uname` response.

The run reuses the QEMU command sequence, checks reconfiguration to 25 Hz at 50% duty, reads the current boot's reset cause, and repeats acquisition and cleanup. Each invocation must return the expected output, fault-free and consistent observation counts where requested, and the immediate `echo $?` status. The invalid command must complete cleanup and return `1`; the following invocation must reacquire successfully. A warm-up precedes the `free` and `ps` snapshots around the repeated runs. Those snapshots are retained for inspection; they are not automatic heap-leak or stack-headroom qualification. `--repeat` accepts 1–100 and defaults to 10. Add `--watchdog` to include a supervised run with a 3000 ms timeout.

The runner writes a JSON result and raw console transcript to a unique serial run directory under `target/pulse-controller-tutorial/`, including on timeout, disconnect or validation failure. `--out DIR` selects a new output directory. The result records the candidate build separately from observed serial execution: matching local files and a NuttX response do not prove which image is installed on the board. Record the installation and any independent image verification alongside the report. Recover to the saved image and verify its identity and normal behavior when ending the hardware trial.

### Integrated controller results

Both boards ran 17 serial invocations on the original firmware revision
`8e94a100`. The runs covered ten repeated acquisition lifetimes, 25 Hz at 50%
duty, cleanup after an invalid command, reacquisition, reset-cause reporting,
and operation with a 3-second watchdog. Each supervised run returned to the
console without rebooting.

| Board | Notifications in observation snapshots | Queue rejections | Sequence gaps | Last receipt interval |
| --- | ---: | ---: | ---: | ---: |
| ESP32-S3 WROOM | 122 | 0 | 0 | 40 ms |
| Pico 2 W | 118 | 0 | 0 | 40 ms |

Receipt times measure notification handling in task context. Electrical
frequency, duty cycle and stop level require independent pin measurements.
[Original hardware qualification](https://github.com/yongkyuns/nxrs/pull/376)
