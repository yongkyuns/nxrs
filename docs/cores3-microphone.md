# CoreS3 microphone bring-up

Use the `cores3-microphone` test profile to record from the original
M5Stack CoreS3 K128's two built-in microphones. It registers a native NuttX
audio input and uses the existing `std-demo` firmware and `nxrecorder` program.
Steady-state capture and competing-session rejection have been tested on
hardware. The [portable Rust audio HAL](../hal/audio/README.md) requires
separate integration and qualification for the stereo codec. The default
CoreS3 navigation and LCD profiles keep their existing configuration.

## Wiring and ownership

| Signal | Connection |
| --- | --- |
| ES7210 control | I2C0, address `0x40`, SDA GPIO12, SCL GPIO11 |
| I2S master clock | GPIO0 |
| I2S bit clock | GPIO34 |
| I2S word select | GPIO33 |
| I2S data into ESP32-S3 | GPIO14 |
| Microphone/codec supply | AXP2101 ALDO2, `VDDA_3V3`, 3.3 V |

The two physical microphones feed ES7210 MIC1/MIC2. Do not interpret the native
codec's four-channel capability report as four onboard microphones. Qualification
uses **two channels, signed 16-bit little-endian PCM, 16 kHz**.

The [CoreS3 board registration](../platform/nuttx/esp32s3/cores3/board/src/esp32s3_microphone.c)
is selected by `CONFIG_ESP32S3_M5_CORES3_MIC`. It requires the physical pins and RX-only I2S0
master mode with MCLK both in Kconfig dependencies and C compile-time guards.
It enables only ALDO2 using masked updates: AXP2101 address `0x34`, register
`0x93` low five bits = 28, register `0x90` bit 1. An already-enabled rail at a
conflicting voltage is rejected rather than changed. AW9523 P0_2 is the speaker
reset, not a microphone enable; the patch does not touch it, charging settings,
or the 5 V boost.

After the supply settles, an ES7210 register read verifies address
acknowledgement before I2S/codec allocation and registration of
`/dev/audio/pcm_in0`. This is not a chip-ID, clock, or PCM-validity test.
Board initialization does not start a recording. The microphone supply remains
enabled for the successful endpoint's boot lifetime, including between sessions.

Native NuttX owns the audio codec, DMA, interrupts and recorder buffers.
The pinned I2S/ES7210 APIs have no board-level destruction operation. Initialization
is called only from the boot thread and caches both success and failure: no retry
allocation loop. On failure, changed ALDO2 fields are restored where I2C permits;
restoration errors are logged, and the voltage is not changed if disabling the
rail fails. Bus references retained by an allocated codec are kept until reset,
even if registration failed. Reboot after a failed bring-up.

## Build and first checks

```sh
python3 -m unittest discover -s tests/host -p test_cores3_microphone.py -v
cargo nxrs build std_demo-cores3_microphone --out target/cores3-microphone
```

Use the [CoreS3 board guide](m5stack-cores3.md) for board details and the
repository's firmware flashing workflow for the produced image.
The new profile keeps Wi-Fi, BLE, speaker transmission, LCD and PSRAM disabled
to isolate initial audio qualification. It uses internal RAM and includes tmpfs.
Verify the resolved `.config` requirements, not merely the TOML requests, before
claiming the firmware build passed. A dropped microphone option is a build error.
Debug symbols and a link map are requested for post-link qualification; verbose
audio logging is not enabled by the profile.

First check that boot has no microphone registration error and that
`/dev/audio/pcm_in0` exists. Then exercise start/stop without retaining audio:

```text
nsh> ls /dev/audio
nsh> nxrecorder
nxrecorder> device /dev/audio/pcm_in0
nxrecorder> recordraw /dev/null 2 16 16000
nxrecorder> stop
nxrecorder> q
```

Wait briefly between `recordraw` and `stop`. A successful `/dev/null` run checks
control flow only: it does not prove either microphone produced valid sound.
Do not substitute `cat /dev/audio/pcm_in0` for the native audio ioctl/buffer
protocol. The existing Rust audio HAL uses that native protocol.

## Retain a short sample

Check `free` first. With at least 128 KiB free, mount a fresh tmpfs and retain
**no more than one second** initially. Stereo 16-bit 16 kHz costs 64,000 bytes/s
before filesystem and recorder overhead. tmpfs is not a bounded recording sink;
never leave the recorder running. With less free memory, stay with `/dev/null`
or use an already-qualified external writable filesystem.

```text
nsh> free
nsh> mkdir /tmp
nsh> mount -t tmpfs /tmp
nsh> nxrecorder
nxrecorder> device /dev/audio/pcm_in0
nxrecorder> recordraw /tmp/mic.pcm 2 16 16000
nxrecorder> stop
nxrecorder> q
nsh> ls -l /tmp/mic.pcm
```

Skip creating/mounting `/tmp` when it is already mounted. Speak or clap during
the short recording and issue `stop` within one second. Copy the file using an
existing file-transfer setup; this profile does not add a network transfer
service. On a host with FFmpeg, convert the raw bytes for listening:

```sh
ffmpeg -f s16le -ar 16000 -ac 2 -i mic.pcm mic.wav
```

Delete the RAM recording before repeating. Do not claim channel identity or
independent microphone response from identical/nonzero buffers alone.

## Startup errors and firmware qualification

The boot probe confirms I2C acknowledgement. The startup patch
`0230-es7210-startup-errors.patch` enables the analog supply circuitry and
the ADC1/2 pair, gates unused ADC3/4 in stereo mode, and configures the external
256fs clock. The original reset sequence set the analog and ADC power-down
bits, which contradicted the ES7210 register definitions. The new sequence is
based on those definitions and M5Stack's standard-I2S CoreS3 configuration.
The profile uses the same 1 ms kernel tick as the other CoreS3 profiles.

The patch also returns the first failed I2C write or I2S setup operation.
If START succeeded before a later I2S setup failure, the driver attempts STOP.
No capture buffers are submitted on those paths. Retrying starts with a fresh
codec reset.

The host test extracts the startup routines from the isolated patched SDK
and compiles them with fault-injected native calls. Its register
oracle checks all 31 writes, every write failure and retry, both session
signatures, two error values and zero/positive I2C return conventions. It checks
the four I2S setup failure points and requires the original driver to fail the
same oracle. The capture-reservation regression also compiles the patched native
upper-half admission path. The same native suite injects I2S admission failures,
retryable stop errors and stop during submission or completion. It checks that
accepted buffers return once and completion waits for retirement. The updated
lifecycle still requires physical repeated capture and stop verification.

Run against the **pristine pinned submodule**, not an already-patched build tree:

```sh
NXRS_REQUIRE_ES7210_SOURCE=1 \
  python3 -m unittest discover -s tests/host -p test_es7210_startup.py -v
python3 -m unittest discover -s tests/host -p test_cores3_audio_build.py -v
```

`NXRS_NUTTX_SOURCE` can select another source directory. The required-source mode
checks the complete pinned ES7210 source blob and fails rather than skipping if
it is absent or different. Ordinary host-only test discovery may skip this one
suite when the optional NuttX submodule is unavailable.

The `CoreS3 microphone qualification` workflow builds two exact-head images
through `cargo nxrs build`: `std-demo` with `cores3-microphone`, and `event-demo`
with the unchanged `m5stack-cores3-gnss` profile. Separate matrix jobs retain
results independently. The normal build applies the complete SDK patch series
and resolves actual Kconfig. Post-link checks verify the patch hashes, pins,
RX-only mode, buffer settings, ELF/binary/map and microphone symbols;
the navigation control must contain neither microphone enablement nor linked
microphone/ES7210 initialization symbols.

Artifacts retain the effective `.config` (including hidden files), firmware,
map, test/build logs, tool archive hashes and an `audio-build-evidence.json`
record tied to the checked-out source SHA. The record hashes the four native
artifacts and the patch application record and explicitly reports `physical_capture_verified: false`. Missing
artifacts or contradictory configuration fail validation; a queued workflow is
not a successful firmware build.

## Physical qualification

A CoreS3 K128 was tested with build `e06dfa68` on December 26, 2026.
The three microphone patches were renumbered after this test to accommodate
an nRF53 patch; their contents are identical.
The verified backup was restored after each trial; the full 16 MiB flash
digest matched the original after the final restore.

| Check | Observed result |
| --- | --- |
| Boot and endpoint | Repeated USB reset and boot; `/dev/audio/pcm_in0` registered. |
| Competing recorder | A second native recorder returned Busy while the first was recording. |
| Stop and reopen | Four successful stop operations, 3.6–3.7 ms each. |
| PCM duration | 29,696 stereo frames in each of two captures (1.856 s at 16 kHz); host recording waits 1.93 and 1.92 s, including startup. |
| Acoustic response | Both channels responded to the Mac's 700 Hz, 1.7 kHz and 5.3 kHz test tones. Steady-state 1.7 kHz amplitudes were at least 60 times the quiet control. |
| Frame duplication | Identical adjacent stereo frames below 0.05% in both steady-state samples; the original uncorrected codec repeatedly output the same frame twice. |
| Steady-state clipping | Zero samples clipped after the first 0.512 s in either capture. |
| Free internal heap | 348,752 bytes before, 348,352 after recording and mounting the RAM filesystem. |

The first capture with the original codec sequence contained repeated adjacent
frames. The codec's analog and ADC power-down settings and ADC clock multiplier
were incorrect for the CoreS3. Correcting those eliminated the systematic
duplicates. Applying the SDK patches through the tracked patch manifest is
required; the independent build inspection checks each patch hash in the
actual SDK receipt.

The first 0.15 s of each recording still included clipped samples during
codec startup. For qualification, keep the raw file and evaluate a window
after 0.5 s. A product capture implementation needs an explicit settling
period before admitting samples to a recording or stream. The native I2S
driver has not been qualified for lossless continuous capture during CPU
or radio overload. Physical cold-power-cycle, separate near-field stimulus
for each microphone and independent electrical clock/supply measurements
remain open. The Mac-only trial verifies acoustic response on both channels.

The board host test compiles the board source with mock native
declarations. It exercises 11 bring-up scenarios and 14 I2C failure cases,
including writes which reach the PMIC but return an error. The codec host
test covers every startup write and I2S setup failure. Broader format
admission, asynchronous DMA fault delivery, and stop/callback quiescence under
faults need separate qualification before enabling the portable audio HAL
on this board.

### Primary references

- [M5Stack CoreS3 documentation](https://docs.m5stack.com/en/core/CoreS3).
- [CoreS3 v1.0 schematic](https://m5stack-doc.oss-cn-shenzhen.aliyuncs.com/490/Sch_M5_CoreS3_v1.0.pdf), power and audio sheets.
- [M5Unified AXP2101 voltage/enable implementation](https://github.com/m5stack/M5Unified/blob/master/src/utility/power/AXP2101_Class.inl).
- [ES7210 datasheet, registers 0x00–0x08 and 0x40–0x4c](https://files.waveshare.com/wiki/common/ES7210_DS.pdf).
- [M5Stack CoreS3 microphone configuration](https://github.com/m5stack/M5Unified/blob/master/src/M5Unified.inl).
- [Pinned NuttX ES7210 driver](https://github.com/apache/nuttx/blob/4268617f28ad0ed7e900a081ea1b33c9347458b3/drivers/audio/es7210.c).
- [Pinned NuttX ES7210 board example](https://github.com/apache/nuttx/blob/4268617f28ad0ed7e900a081ea1b33c9347458b3/boards/xtensa/esp32s3/lckfb-szpi-esp32s3/src/esp32s3_board_es7210.c).
