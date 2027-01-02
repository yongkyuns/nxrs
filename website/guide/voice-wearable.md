# Voice wearable in the browser

Explore voice recording, offline storage and synchronization with a paired phone. The browser runs the same portable Rust application logic used by the Nordic firmware, including the audio record and transfer path.

The real gesture recognizer, ordered-record admission, IMA ADPCM codec, clip commit and assistant reply policy execute in WebAssembly. Choose a prerecorded synthesized command or your live microphone. Both supply ordered 16 kHz PCM blocks to the same recorder. The phone displays a waveform from the received IMA blocks. The sample command has a controlled timer reply; live microphone input defaults to recording without a scripted reply. The browser models the authenticated application peer with deterministic delivery intervals. For device timing, radio behavior, recognition latency and power measurements, use the relevant native firmware and companion tests on their intended hardware.

## Try the wearable

<!-- wearable-demo -->

1. Pair the phone. Select **Live microphone** and allow browser access, or leave **Sample command** selected. Hold the physical button or **Hold button** for at least 300 ms. The LED turns on, and the phone receives the decoded audio waveform and sample duration. Release after a few seconds to commit the clip. Browser microphone capture is released when the recording stops; the audio stays in this demo. With the sample command, the assistant sends its modeled five-minute timer reply.
2. Tap once, then hold for at least 300 ms within 1.2 seconds. Release to leave memo capture running. Tap again to stop. Two taps followed by a hold selects extended capture. Both record locally.
3. Select **Request last clip** before granting sync and observe the denial. Tap three times, then hold and release to grant the current session access. Request the clip again. The phone assembles actual committed records in bounded chunks. Disconnect partway through, reconnect, and request again before and after granting fresh local consent. Progress resumes at the retained byte offset. Play the decoded audio once the terminal record is received.
4. Disconnect during push-to-talk, congest the link or disable the assistant reply. The local capture continues and the owner reports the delivery failure or reply timeout. Clear **Sufficient battery power** or use the microphone fault control during capture to exercise retirement.
5. Expand **Device fault and restart controls** to cancel, advance simulated time or restart the device. The previous committed clip remains readable from modeled NOR flash after fresh local consent. The phone keeps its downloaded audio across disconnect and device restart.

The LED and microphone readout show the capture lifecycle. The browser supplies audio blocks and models the application peer. Clip validation, deadlines and local consent stay in the Rust recorder.

## How the application is composed

| Responsibility | Component |
| --- | --- |
| Button gestures, recording modes, feedback and reply policy | [Voice wearable app](../../app/voice-wearable/src/lib.rs), [gesture recognizer](../../app/voice-wearable/src/gesture.rs) |
| Ordered 320-sample blocks and IMA encoding | [Audio HAL](../../hal/audio/) |
| Durable records, clip cursors and history validation | [Recording service](../../service/recording/) |
| Authenticated peer, transfer and history requests | [Connectivity service](../../service/connectivity/) |
| Button, LED, battery, microphone and raw flash | [HALs](hardware.md) selected by the profile |

The application supplies its recording and command policy. Device ownership, cancellation and native resource retirement belong to the HALs. The [browser fixture](../../tests/browser/wearable-demo/) operates at the portable application and peer boundaries, using sample or microphone PCM and modeled flash. Use [device emulation](emulation.md) to exercise the native app runtime, scheduler and radio boundary.

## Run the firmware example

<figure class="board-figure">
  <img src="../../docs/assets/platforms/nrf5340-dk.webp" width="711" height="711" alt="Nordic nRF5340 development kit with its exposed pin headers" loading="lazy">
  <figcaption><a href="status.md#nordic-nrf5340-dk">Nordic nRF5340 DK</a>.</figcaption>
</figure>

From the NXRS root after [host setup](getting-started.md), run the actual portable product scenarios:

```sh
cargo test -p voice-wearable
```

The [NuttX SIM example](../../app/voice-wearable/README.md) runs the ordinary firmware command with a file-backed microphone, native button and LED and raw flash models. Inspect the resulting encoded audio and sample count. Prepare the [Nordic target tools](../../tests/nuttx-std/renode/README.md) before building the reference application:

```sh
cargo nxrs build voice_wearable-nrf5340
```

See the [voice wearable README](../../app/voice-wearable/README.md) for the runtime, storage contract and hardware setup, or [device emulation](emulation.md) for the trade-offs between test levels.
