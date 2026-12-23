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
