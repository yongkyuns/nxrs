# Nordic instruction-level tests with Renode

Use Renode when a test needs actual Nordic MCU instructions, registers or
interrupts. The normal NXRS build selects the NuttX board and test profile.
The runner loads its ELF into the modeled board, supplies device inputs and
checks the resulting console and peripheral events. The app and service code
use the same capability interfaces as on hardware.

## RTC sleep and wake

Install Renode 1.17.1 and the [NuttX build tools](../../../docs/build-system.md).
Build the firmware with the RTC test profile (the board's default remains
SysTick):

```sh
cargo nxrs build --app std-demo --profile nrf52840-dk-rtc --out target/nordic-rtc
```

Stock Renode 1.17.1 does not implement the RTC overflow event. Obtain the
matching [RTC model source](https://github.com/renode/renode-infrastructure/blob/137582ff0564c25f0bf3ea24870018c87a66f88c/src/Emulator/Peripherals/Peripherals/Timers/NRF52840_RTC.cs)
from the pinned infrastructure revision (save the raw source as
`NRF52840_RTC.cs`). Run:

```sh
python3 tests/nuttx-std/renode/rtc.py \
  --image target/nordic-rtc/nuttx/nuttx \
  --out target/nordic-rtc-test \
  --rtc-source NRF52840_RTC.cs \
  --platforms /path/to/renode/platforms
```

Pass `--renode /path/to/renode` if the executable is outside `PATH`. On macOS,
`platforms` is inside `Renode.app/Contents/MacOS`. The preparation step verifies
and patches only a local model source copy, derives the board from the installed
platform definitions and leaves the installation intact. The standard runner
loads that model and the unchanged ELF. Without the two model options, the
same test reproduces the stock emulator failure. Choose a new output directory
for each run so logs cannot be confused with earlier tests.

The test exercises the nine Rust std recipes, a 10-second scheduler sleep and
a 1032-second sleep across two wraps of the RTC's 24-bit counter. The real CPU WFI and
native RTC interrupt hooks verify the wake path. Renode 1.17.1 with the model
correction passed on Apple Silicon. The native nRF52 and nRF53 RTC register
models also run in `tests/nuttx-std/test-patches.py`.

This checks native tickless behavior on a modeled nRF52840. It does not measure
sleep current, physical oscillator drift or Nordic radio and DMA behavior.

## Adding a test

Use `run.py` to load an ELF and run a monitor sequence, keeping board models in
`.repl` files and assertions in the test. The DK overlay selects legacy UART
mode to match the native NuttX serial driver. Supply other modeled peripherals
at the device boundary the test needs. Reuse existing native lower-half models
and wire peers where their contracts match. See the
[emulation guide](../../../website/guide/emulation.md) for the relationship to
QEMU and NuttX SIM.

## Ordered PDM microphone

The nRF52840 DK profile selects the same NuttX PDM driver used by nRF5340.
Build the existing audio qualification executable:

```sh
cargo nxrs build --manifest-path tests/nuttx-std/audio/Cargo.toml \
  --profile nrf52840-dk-pdm --out target/nordic-pdm
```

Obtain the matching [PDM model source](https://github.com/renode/renode-infrastructure/blob/137582ff0564c25f0bf3ea24870018c87a66f88c/src/Emulator/Peripherals/Peripherals/Sound/NRF52840_PDM.cs)
from the same pinned infrastructure revision. The stock model raises STARTED
at the end of the DMA block and continues scheduling transfers after STOPPED.
The local model correction latches the next buffer at STARTED and stops the
periodic DMA event before reporting STOPPED. It delivers complete blocks and
omits partial samples on stop, consistent with the ordered capture contract.

```sh
python3 tests/nuttx-std/renode/audio.py \
  --image target/nordic-pdm/nuttx/nuttx \
  --out target/nordic-pdm-test \
  --rtc-source NRF52840_RTC.cs --pdm-source NRF52840_PDM.cs \
  --platforms /path/to/renode/platforms
```

The runner supplies an independent signed PCM ramp and invokes the normal
`audio_capture` command. It checks sample order after three discarded warmup
blocks, reopen, loss reporting, continuous 250-block acquisition, starvation
and cleanup. The same command with `--pdm-source` omitted reproduces the stock
PDM model's failure. Both Nordic native builds use the shared capture state
machine; family-specific header bindings supply MMIO addresses, GPIO and the
clock configuration. Renode verifies the nRF52840 path, and physical microphone
and nRF5340 model qualification remain separate.

## BLE H4 and GATT

This test connects the native Nordic UART1 driver and NuttX H4 shim to the
same Bumble controller and modeled BLE link used by the tracker fixtures. It
selects legacy advertising, matching the NuttX host's supported HCI reporting
mode. Install the pinned host peer dependencies from the [tracker test setup](../tracker-sim/README.md).

```sh
cargo nxrs build --manifest-path tests/nuttx-std/ble/Cargo.toml \
  --bin gatt-client --profile nrf52840-dk-ble-renode \
  --target-c-source tests/nuttx-std/tracker-sim/h4_init.c \
  --out target/nordic-ble

python3 tests/nuttx-std/renode/ble.py \
  --image target/nordic-ble/nuttx/nuttx \
  --out target/nordic-ble-test --rtc-source NRF52840_RTC.cs \
  --platforms /path/to/renode/platforms
```

The existing GATT fixture scans, connects, discovers, writes and reads back
100 independent 20-byte values, disconnects and joins its workers. Renode
runs it twice on one firmware boot; the host checks all 200 values and the
command exit codes. This tests the real Nordic UART, H4, NuttX BLE host and
Rust GATT HAL. The controller and peer exchange are modeled. Product TLS
pairing, protected credential provisioning and physical radio behavior require
separate qualification.

## Voice recording and reboot

The ordinary voice wearable runs on the native Nordic PDM, GPIO button and
LED drivers, the shared bounded TWIM driver and the nPM1300 power gauge.
The fixture supplies a register response for external power and a separate
external RAMMTD region for settings and recordings. RAMMTD simulates NOR
program and erase behavior through the ordinary NuttX MTD interfaces. The
runner retains only those external bytes between fresh Renode machines.

```sh
cargo nxrs build --app voice-wearable --profile nrf52840-dk-voice-renode \
  --target-c-source tests/nuttx-std/voice/renode_init.c \
  --out target/nordic-voice

python3 tests/nuttx-std/renode/voice.py \
  --image target/nordic-voice/nuttx/nuttx \
  --out target/nordic-voice-test --rtc-source NRF52840_RTC.cs \
  --pdm-source NRF52840_PDM.cs --platforms /path/to/renode/platforms
```

The test denies recording without power, then admits a held-button recording
and observes the indicator, microphone worker retirement and CPU WFI. The
same independent record oracle checks ADPCM blocks, sample offsets, stream
identity and CRCs across both boots. The test-only TWIM model implements DMA
transfers and repeated START/STOP at the device protocol boundary; it does
not simulate electrical bus timing. The shared native driver keeps its
bounded DMA ownership and failure recovery on both Nordic families.

Measured nRF52840 qualification: 18,880 samples in each of two committed
clips, preserved first clip after the second boot, and 4 KiB initialization
stack with 2,352 bytes used. The model does not qualify physical SPI/QSPI NOR,
radio or protected credential custody. Product authenticated pairing remains
unavailable until its selected providers are qualified.
