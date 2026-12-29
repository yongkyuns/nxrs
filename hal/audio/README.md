# Microphone capture

`nxrs-audio` provides exclusive capture as 320-sample blocks of mono PCM16 at
16 kHz. `Capture` reads a complete block into caller storage. `Stream` runs the
existing capture worker and retains the latest complete block for a slower
consumer. Sample offsets identify skipped blocks.

## Select the configured microphone

Enable the `audio` feature on `nxrs-device` and keep a direct `nxrs-audio`
dependency for the HAL traits. `device::audio::audio()` and `primary_audio()`
return the same permanent `audio::Device`, whose ID is `audio`. Getting that
reference does not open a descriptor or start a worker.

```rust,ignore
use audio::{Capture, Device};
use std::time::{Duration, Instant};

let mut microphone = device::audio::primary_audio().open()?;
let mut samples = [0; audio::SAMPLES_PER_BLOCK];
let frame = microphone.read(Instant::now() + Duration::from_secs(1), &mut samples)?;
microphone.stop(Instant::now() + Duration::from_secs(1))?;
```

The existing `audio::open()` and `audio::stream()` use the same owner
as the named device. A competing synchronous open returns `Busy`. Streaming
acquires inside its worker, so `stream()` can return before admission succeeds;
`Stream::take()` and `Stream::stop()` report admission or startup errors. Named
access preserves this behavior and returns the existing capture or stream directly.

## Ordered recording

For voice commands and stored audio, use `Device::ordered` (or `audio::ordered`)
with an existing consumer-owned endpoint. The capture worker offers each complete
320-sample PCM block in order. Its callback receives a borrowed block, valid
until the callback returns.

```rust,ignore
use audio::{Device, Event, OrderedStream};

fn start_capture(
    sink: impl for<'a> FnMut(Event<'a>) -> messaging::DeliveryResult<Event<'a>> + Send + 'static,
) -> Result<impl OrderedStream, audio::DeviceError> {
    device::audio::audio().ordered(sink)
}
```

The sink must copy accepted blocks into bounded destination storage, return
rejected events immediately and keep encoding, flash writes, and network I/O
outside the callback. Admission confirms that the destination owns a copy;
durable recording and transfer acknowledgement belong to their respective owners.
The operation uses the same native device, cancellation and worker budget as
latest-block streaming, without a HAL output queue or another worker.

Every block has a session-relative first sample offset and a shared monotonic
completion observation in microseconds. Native buffering, copying and requeue
time affect that observation; it is not a hardware capture epoch. The first
unavailable offset is retained if a read fails or the destination rejects a
block. A discontinuous source offset also ends the session. Previously admitted
blocks remain available in their original order. Native faults do not imply a
known lost sample count; the existing I²S provider counts successfully captured
blocks. A loss-sensitive lower half must explicitly report overruns rather than
silently resume after dropped DMA samples.

On a fault the worker offers `Event::Failed` once. A full or closed destination
can reject that notification; the outcome remains available from `join()`.
Call `request_stop()` to wake acquisition and keep the destination alive until
`join()` completes. A complete in-flight read can still be admitted during
cancellation. `stop()` combines both operations. `OrderedError::Pending` means
the bounded join wait elapsed; retry join while the source and callback context
remain retained. A joined failure preserves both the original fault and a
possible native retirement error.

The payload rate is 50 blocks/second or 32,000 PCM bytes/second. An eight-block
destination reserves 5,120 payload bytes (plus metadata) and covers only 160 ms
of stalled consumption. Choose capacity from the consumer's worst-case stall
and outstanding work. The HAL reserves no destination slots. Its steady-state
path reads one 640-byte PCM block, offers a borrow after the native buffer
returns to capture, and constructs typed failures without allocation.
Fixed-priority destination admission and target stack/latency still need
qualification with the selected product.

### Compact audio payload

`audio::codec::ima_adpcm::encode` and `decode` convert one PCM block to or
from 164 bytes using a portable integer IMA ADPCM codec. The format is
independently decodable per block. Its four-byte header contains a signed
little-endian PCM predictor, initial index (0–88), and zero reserved byte.
There are 319 low-nibble-first codes followed by one zero padding nibble.
Malformed header/padding is rejected before producing samples. This is a
lossy codec; timestamps, sequence, identities and recording format remain
consumer-owned metadata.

Storage/transport carries 8,200 bytes/second before its own framing, about
one quarter of PCM. Encoding and decoding operate on fixed caller arrays.
At 128 MHz, a target budget of 100 cycles per sample corresponds to 0.25 ms
per 20 ms block (1.25% of one CPU). Host tests verify an independent IMA
ADPCM reference vector and exact ordered fixture PCM, plus saturation,
discontinuity, cancellation, retirement and terminal loss retention.
Actual Nordic cycle cost, PDM DMA and physical audio remain unqualified.

## Profile and aliases

The NuttX capture path uses `[audio].device = "/dev/audio/pcm_in0"`. Paths
are normalized before validation and generation. The native format defaults to
`stereo-pcm32` and requires `slot = "left"` or `"right"` to select one I²S
channel. The [`esp32s3-camera-microphone` profile](../../tests/profiles/esp32s3-camera-microphone.toml)
selects the existing BSP registration, native configuration and stereo input.

A lower half that registers signed little-endian mono PCM16 capture at 16 kHz
uses the following profile table. Omit the stereo slot when selecting mono.

```toml
[audio]
device = "/dev/audio/pcm_in0"
format = "mono-pcm16"
```

The HAL configures the lower half using its native PCM subtype, bit width and
channel count. A complete mono block has 640 bytes, which are copied directly
into the caller's signed PCM16 sample array. Both input formats publish the
same 320-sample block contract and use the same ownership and retirement path.
The selected lower half must admit the requested format and report complete
buffers and faults through the NuttX audio notification API.

A profile extending it can add names through the shared generator:

```toml
extends = "esp32s3-camera-microphone"

[composition]
version = 1
mode = "hardware"

[aliases]
audio_microphone = "audio"
```

`device::audio::microphone()` then refers to the same object as `primary_audio()`.
Profiles without a composition header keep the default accessors. Unbound and
host profiles return `Unsupported`; they do not acquire a microphone.

## Retirement and resource costs

Capture retains ownership until stop, unsubscribe and buffer release succeed
and its descriptors close. Synchronous capture retires on scope exit. Call
`Capture::stop` explicitly to observe retirement failures. Native controls run
on the calling task and must return for the supplied deadline to be observed.
Drop uses the existing 250 ms native stop retry budget for an active source
and retains unfinished native resources. After a failed explicit stop, Drop
retains the source for a later open to retry before admitting another owner,
with native cleanup outside the retention lock.

For callers that need bounded retirement, `Stream::stop` wakes capture and waits
up to 500 ms for the existing worker (100 ms read and 250 ms native stop budgets,
plus scheduling margin). A timeout leaves the worker, buffers and admission live.
Retry stop to observe completion. Drop requests cancellation without joining,
so even a stuck native ioctl cannot hold the caller in its destructor. Late
completion releases the admission only after the source has retired. A failed
native cleanup retains the source for another open to retry.

Named access moves the existing admission flag into the permanent device. It
adds no capture-handle allocation, queue or worker. The native HAL asks the
configured lower half for its buffer geometry before allocating. It admits two
or three complete 20 ms buffers and a notification queue with two extra entries
for error and completion. Lower halves that report the query unsupported keep
the existing two-buffer path. Stereo input reserves 2,560 sample bytes per
buffer and mono input reserves 640, before APB headers and chip-specific
alignment padding. Streaming reserves its existing 16 KiB MCU worker stack and
uses one latest-block slot.
The [matched Home Cam build](../../docs/dropbear-ssh.md#lifecycle) covers the
linked resource cost with both audio and SSH selected.

`cargo test -p nxrs-audio --lib` checks shared sessions and workers. On Unix hosts
it also runs the production NuttX Rust owner with test native controls, covering
partial startup, competing capture and stream requests, stalled submission and
STOP, Busy retirement through the deadline, detached worker completion,
reopen after retained cleanup, PCM16 configuration and exact buffer sizing,
mono sample decoding/requeue and malformed block retirement. The
[capture fixture](../../tests/nuttx-std/audio/src/main.rs) checks named/default
admission, ordered delivery, rejection, retirement and reopening.

## Native PCM16 simulation

With the [native simulator prerequisites](../../docs/emulation.md#nuttx-sim-native-tracker-on-apple-silicon),
run the same Rust capture API through NuttX's file-backed audio lower half:

```sh
cargo nxrs build --manifest-path tests/nuttx-std/audio/Cargo.toml \
  --profile nuttx-sim-audio --bin audio-capture --command audio_capture \
  --target-c-source tests/nuttx-std/audio/sim_init.c --out target/nuttx-sim-audio
python3 tests/nuttx-std/audio/sim.py target/nuttx-sim-audio/nuttx/nuttx
```

On Apple Silicon the image passes 134 native ABI checks and negotiates three
640-byte buffers via the stock lower half. The test verifies 4,160 signed
samples, ordered rejection at sample 1,280, and reopening. The fixture selects
native tickless timing with 100 µs resolution. The [voice application test](../../app/voice-wearable/README.md)
checks sustained ordered encoding and durable recording at approximately 50 blocks/s.
Physical PCM acquisition, sustained DMA delivery, stack and CPU cost still
require target qualification. The ESP32-S3 workflow continues to build the
same fixture against its existing I²S driver.

## Nordic PDM integration

The NXRS native nRF53 patch registers a PDM lower half on the DK application
core. The nRF5340 produces 16 kHz PCM16 directly from a 1.28 MHz PDM clock
with ratio 80, but the T5838
specifies clock ranges of 0.4–0.8 and 2–3.7 MHz for its two voice modes.
The IM72D128V01 specifies a normal-mode range of 1.2–1.65 MHz and is a possible
reference replacement. See the [nRF5340 PDM specification](https://docs.nordicsemi.com/r/bundle/ps_nrf5340/page/pdm.html),
[T5838 reference](https://invensense.tdk.com/wp-content/uploads/2022/08/AN-000278-T5838-Flex-EVB-User-Guide-v1.2.pdf)
and [IM72D128V01 datasheet](https://www.infineon.com/assets/row/public/documents/30/49/infineon-im72d128-datasheet-en.pdf).

The [DK qualification profile](../../tests/profiles/nrf5340-dk-pdm.toml)
selects P0.04 (A0) for clock, P0.05 (A1) for data and rising-edge sampling
for the IM72D128V01 with SELECT tied low. It enables the crystal clock and
reserves TIMER2 for an independent 1 MHz, 32-bit deadline counter. The driver
starts only after all three 640-byte audio buffers are submitted. A fourth
640-byte scratch buffer discards startup transients for 60 ms and protects
against buffer starvation. EasyDMA writes directly into the admitted APBs.

STARTED grants the next buffer pointer and confirms the preceding transfer
completed. Each transition is checked against the absolute 20 ms timeline
with a 2 ms early and 12 ms late tolerance, independent of scheduler ticks.
The modular counter supports rollover and assumes the ISR is serviced within
half a counter wrap (about 35 minutes). A missed transition or starvation ends
the session. The ISR queues bounded HPWORK notification. The worker returns
completed buffers and reports the error. STOPPED and the last callback form
the retirement barrier. STOP waits up to 100 ms and preserves unfinished
ownership on timeout. Last close disables further upper-half notifications
before requesting STOP and admits a new session only after DMA retires. Native
SHUTDOWN also retires the listener, so callers close and reopen afterwards.

The 64 MHz Cortex-M33 qualification link used 170,748 bytes of program memory
and 8,116 bytes of static RAM. The native driver object contains 2,287 bytes
of code and read-only data, 136 bytes of initialized state and 640 bytes of
BSS scratch. Each APB allocation requests 796 bytes (including its 156-byte
header). Driver state and APBs therefore require 3,164 bytes before allocator
metadata, queue storage and stacks. The profile reserves eight native message
nodes for the five possible outstanding audio notifications, and a 2 KiB
HPWORK stack. Combined products must budget their native queue users together.

The hardware generates 50 normal STARTED interrupts per second. The linked
ISR contains 120 instructions across all branches, including fault paths. A
conservative budget of 1,000 cycles per interrupt and 3,000 cycles for the
deferred native callback corresponds to 200,000 cycles/s, or 0.31% of the
64 MHz core before Rust processing and contention. Physical cycle, stack,
sampling and combined-load measurements remain open.

Build the DK reference fixture with the standard native toolchain, then
run `audio_capture --pdm-qualification` in NuttShell on the connected DK:

```sh
cargo nxrs build --manifest-path tests/nuttx-std/audio/Cargo.toml \
  --profile nrf5340-dk-pdm --bin audio-capture --command audio_capture \
  --out target/nrf5340-dk-pdm
```

The physical qualification command checks 250 blocks at 50 Hz, completion
gaps below 40 ms, deliberate consumer starvation and reopening. It does not
print or store microphone samples. The native link and simulated register
test establish ABI and ownership behavior, including delayed STARTED events,
starvation, lost worker notification, STOP timeout, last close, and over
214,000 frame transitions across a full TIMER2 wrap. To reproduce the
register test with the pinned NuttX submodule and host C compiler, run

```sh
python3 tests/nuttx-std/test-patches.py PatchSeriesTests.test_nordic_pdm_direct_dma_ownership
```

The nRF52840 DK uses the same capture state machine with its own native
register, GPIO and clock bindings. The [Renode test](../../tests/nuttx-std/renode/README.md#ordered-pdm-microphone)
exercises the actual nRF52840 image with modeled PDM EasyDMA and an independent
PCM input. It sustained 50.000 blocks/s with a maximum virtual completion gap
of 20.020 ms over 250 blocks and recovered from deliberate starvation. Both
Nordic native builds passed the ABI checks. Physical DK testing remains pending.
