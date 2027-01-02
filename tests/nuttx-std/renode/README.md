# Nordic instruction-level tests with Renode

Use Renode when a test needs actual Nordic MCU instructions, registers or
interrupts. The normal NXRS build selects the NuttX board and test profile.
The runner loads its ELF into the modeled board, supplies device inputs and
checks the resulting console and peripheral events. The RTC, PDM and wearable profiles inherit the physical nRF52840 DK profile.
The wearables use the DK as a proxy for nRF5340 production hardware. They reuse
the production nPM1300 and MAX30208 device declarations, while test overlays
select RAM-backed MTD and LCDDEV/UINPUT models. Native UART, TWIM and PDM
drivers and the Rust HALs retain the normal execution paths. The runner uses
the same capability interfaces as on hardware.

## Run the CI suites

On Linux x86-64, prepare the standard ARM NuttX build tools, Python 3.13 with
`kconfiglib==14.1.0` and `bumble==0.0.236`, and the pinned nightly Rust toolchain
with `rust-src`. Install the verified portable [Renode 1.17.1 release](https://github.com/renode/renode/releases/tag/v1.17.1)
and the pinned model inputs with the same script used by CI:

```sh
bash tools/install-renode-tools.sh
bash tests/nuttx-std/renode/qualify.sh drivers
cargo nxrs fetch tls
bash tests/nuttx-std/renode/qualify.sh wearables
```

The drivers suite runs RTC, PDM and H4/GATT. The wearables suite runs ordinary
voice and watch behavior plus both authenticated wearable peer scenarios.
The suite reuses one firmware build directory sequentially. Each case saves
the firmware, configuration, provider selection, logs and result data separately.

On macOS, use the portable Renode app and the pinned source files described
below. Pass its executable directory, the model directory and the desired
output directory to the same script:

```sh
bash tests/nuttx-std/renode/qualify.sh drivers /path/to/Renode.app/Contents/MacOS /path/to/models target/nordic-tests
```

Individual runners accept `--build-dir` to build and run, or `--image` to use
an existing image. For details on how each case is built and verified, see
the sections below.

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
native RTC interrupt hooks verify the wake path. Hook timestamps and the voice
fixture's LED states are recorded in dedicated files so asynchronous Renode
logs cannot split observations. Renode 1.17.1 with the model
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
Rust GATT HAL. The controller and peer exchange are modeled. The authenticated wearable test below exercises the same H4 controller with the actual TLS peers; physical radio and protected provisioning remain separate.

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
  --target-c-source tests/nuttx-std/recording/recording_fixture.c \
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
radio or protected credential custody. The connected fixture below exercises authenticated pairing with modeled credentials and entropy.

## Smartwatch display, temperature and history

The normal smartwatch entry uses the same Nordic TWIM controller and the
MAX30208 model, which supplies a 36.25°C reading. The display uses the same
native LCDDEV lower half as NuttX SIM, with its framebuffer stored outside
MCU RAM. The fixture injects test touch samples through NuttX UINPUT and shares
the MTD registration helper with Voice Wearable and the SIM tests. Optional
IMU and optical capabilities are unavailable in this profile.

Obtain the pinned [MAX30208 model source](https://github.com/renode/renode-infrastructure/blob/137582ff0564c25f0bf3ea24870018c87a66f88c/src/Emulator/Peripherals/Peripherals/Sensors/MAX30208.cs).
The local model correction advances consecutive register reads and preserves
the FIFO data port's streaming behavior.

```sh
cargo nxrs build --app smartwatch --profile nrf52840-dk-watch-renode \
  --target-c-source tests/nuttx-std/display/lcddev_lab.c \
  --target-c-source tests/nuttx-std/smartwatch/touch_input.c \
  --target-c-source tests/nuttx-std/smartwatch/renode_init.c \
  --target-c-source tests/nuttx-std/recording/recording_fixture.c \
  --out target/nordic-watch

python3 tests/nuttx-std/renode/watch.py \
  --image target/nordic-watch/nuttx/nuttx \
  --out target/nordic-watch-test --rtc-source NRF52840_RTC.cs \
  --temperature-source MAX30208.cs --platforms /path/to/renode/platforms
```

The runner observes Home and Activity tab pixels after the native touch event,
WFI transitions, and a real one-minute summary on each boot. It checks validity
flags, the temperature, source/record identity and CRCs; the previous record
remains intact after the new boot. Both boots used 2,344 bytes of the 4 KiB
initialization stack, 4,736 bytes of the smartwatch task stack and 1,576
bytes of the history worker stack. The display, touch and raw storage models
supply the native lower-half interfaces. Physical SPI display, touch wiring,
optical/IMU sensing, protected credential provisioning and RF remain separate
qualification.

## Authenticated wearable BLE

Use the same voice and watch device profiles, plus the shared H4 and
connected-test overlays. The qualification executable calls the ordinary
product composition with a modeled credential store and a bounded
host-random entropy device. The actual Rust BLE and TLS providers perform
the authentication and transfer. The normal product entry still requires
its admitted protected credential and hardware entropy providers.

Use Python 3.13 or newer with TLS-PSK support and the same pinned Bumble
peer dependencies as the tracker tests. Build the voice and watch targets
with the existing native helpers. The H4 overlay is also used by the
standalone GATT test above.

```sh
cargo nxrs build --manifest-path tests/nuttx-std/renode/wearable-peer/Cargo.toml \
  --bin voice_wearable --features voice,probe --stack-size 24576 \
  --profile nrf52840-dk-voice-renode \
  --overlay tests/profiles/nrf52840-dk-h4.overlay.toml \
  --overlay tests/nuttx-std/renode/wearable-peer/peer.overlay.toml \
  --target-c-source tests/nuttx-std/voice/renode_init.c \
  --target-c-source tests/nuttx-std/recording/recording_fixture.c \
  --target-c-source tests/nuttx-std/tracker-sim/h4_init.c \
  --target-c-source tests/nuttx-std/renode/wearable-peer/init.c \
  --out target/nordic-voice-peer

cargo nxrs build --manifest-path tests/nuttx-std/renode/wearable-peer/Cargo.toml \
  --bin smartwatch --features watch,probe --stack-size 12288 \
  --profile nrf52840-dk-watch-renode \
  --overlay tests/profiles/nrf52840-dk-h4.overlay.toml \
  --overlay tests/nuttx-std/renode/wearable-peer/peer.overlay.toml \
  --target-c-source tests/nuttx-std/display/lcddev_lab.c \
  --target-c-source tests/nuttx-std/smartwatch/touch_input.c \
  --target-c-source tests/nuttx-std/smartwatch/renode_init.c \
  --target-c-source tests/nuttx-std/recording/recording_fixture.c \
  --target-c-source tests/nuttx-std/tracker-sim/h4_init.c \
  --target-c-source tests/nuttx-std/renode/wearable-peer/init.c \
  --out target/nordic-watch-peer
```

Run the two product scenarios with the pinned model sources described above.

```sh
python3 tests/nuttx-std/renode/wearable-peer/qualify.py \
  --app voice --image target/nordic-voice-peer/nuttx/nuttx \
  --out target/nordic-voice-peer-test --rtc-source NRF52840_RTC.cs \
  --pdm-source NRF52840_PDM.cs --platforms /path/to/renode/platforms

python3 tests/nuttx-std/renode/wearable-peer/qualify.py \
  --app watch --image target/nordic-watch-peer/nuttx/nuttx \
  --out target/nordic-watch-peer-test --rtc-source NRF52840_RTC.cs \
  --temperature-source MAX30208.cs --platforms /path/to/renode/platforms
```

The independent peer uses TLS 1.2 PSK with AES-128-GCM, exercises wrong-key
rejection, reconnect and renewed local history consent. The voice scenario
verifies ordered live audio through GATT notifications, sends an authenticated
assistant reply, then verifies the complete committed clip and its terminal
record through the supported GATT read/write transport. The watch scenario
verifies notifications, local touch consent, a real minute summary and resumed
history. The QEMU tracker fixture uses the same BLE peer transport. The connected overlay uses
1 Mbaud and 256-byte IOBs to negotiate ATT MTU 247. The modeled controller retains
its small ACL payload, so live TLS records exercise fragmentation. Eight controller
ACL credits and 32 native IOBs bound the transport. Sixteen IOBs are available
to the notification transmit queue and sixteen are reserved for incoming and
control traffic. With the previous eight-buffer pool and no reserve, the H4
receive worker could block the shared HPWORK queue waiting for an IOB, starving
the PDM buffer return path and stopping a recording.

During live voice capture, the runner advances Renode in 10 ms guest-time
steps, allowing a 20 ms pause for host H4 dispatch between steps. A separate
completion file confirms each monitor step even when asynchronous UART logs
interrupt monitor output. A 120-second host watchdog bounds the capture
without changing the guest-time deadlines. The button
stays pressed until 64 complete blocks arrive, exercising multiple durable
record batches. The first 16 must arrive within 1.5 seconds of guest time and
all 64 within three seconds. After block 16, the peer withholds all eight ACL
credits during four 10 ms guest steps, then returns them as individual
completion events while the microphone continues capturing. The guest still
runs the native PDM, UART, TLS and application code
at the normal modeled clock rates; the test checks 50 Hz guest timestamps,
every sample and the committed history. The voice peer saves native PDM
interrupt, worker and stop-fault timestamps in its Renode log. A failed capture
also retains the guest's committed recording for diagnosis.

In Renode 1.17.1, voice delivered 20,800 contiguous samples at 50 blocks/s,
recovered all 10,660 committed audio bytes and verified its terminal record.
The watch delivered a notification and touch dismissal, and recovered a
36.25°C minute record after reauthentication. Both rejected the incorrect
key and required fresh local consent. The test verifies that the native link
reference is released, the same reserved TX worker returns to its semaphore
wait, and the microphone worker exits. Voice
uses immediate cumulative notification ACKs in this reproducible test; the
15 ms cadence and multi-notification history frames need further modeled
link qualification ([#756](https://github.com/yongkyuns/nxrs/issues/756));
select those test conditions with `--voice-ack-ms 15` and
`--voice-history-notifications`.

Renode models the H4 controller and legacy-mode UART1 transport. Physical
nRF52840 UART1 uses UARTE; the selected legacy model tests the native serial
driver contract. The mocked credential store and host-generated entropy
exercise the app's admission contract and actual TLS protocol without
establishing physical storage protection or Nordic RNG quality. Native
nRF5340 application/network-core execution, RF throughput, electrical
timing and physical current measurements remain separate qualifications.
