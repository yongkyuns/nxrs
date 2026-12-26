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

The implemented NuttX capture path uses `[audio].device = "/dev/audio/pcm_in0"`
and `slot = "left"` or `"right"`. Paths are normalized before validation and
generation. The slot selects one of the native I²S slots; both selections refer
to the same endpoint and share ownership. The
[`esp32s3-camera-microphone` profile](../../tests/profiles/esp32s3-camera-microphone.toml)
selects the existing BSP registration and native configuration.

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
adds no capture-handle fields, allocation, queue or worker. The existing native
path still uses two 2,560-byte sample buffers and a four-message notification
queue. Streaming reserves its 16 KiB MCU worker stack in the HAL and uses one latest-block slot.
The [matched Home Cam build](../../docs/dropbear-ssh.md#lifecycle) covers the
linked resource cost with both audio and SSH selected.

`cargo test -p nxrs-audio --lib` checks shared sessions and workers. On Unix hosts
it also runs the production NuttX Rust owner with test native controls, covering
partial startup, competing capture and stream requests, stalled submission and
STOP, Busy retirement through the deadline, detached worker completion and
reopen after retained cleanup. The
[capture fixture](../../tests/nuttx-std/audio/src/main.rs) checks named/default
admission on a target; host checks do not qualify the target ABI or physical DMA.
The ESP32-S3 std workflow builds and links that fixture against the real NuttX
audio implementation with disposable signing keys. This is a build check;
capturing microphone samples and measuring DMA timing still require the board.
