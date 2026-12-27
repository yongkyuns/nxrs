# Voice wearable in the browser

How can a pendant or ring capture voice on demand, preserve recordings offline and sync only when the user allows it? Try the same Rust product owner that runs on the Nordic firmware. The browser models the single button, status LED, 16 kHz microphone, battery, raw flash and authenticated phone peer.

The real gesture recognizer, ordered-record admission, IMA ADPCM codec, clip commit and assistant reply policy execute in WebAssembly. A short synthesized spoken command supplies the PCM input. The phone is a controlled peer with a fixed timer reply. Physical Bluetooth, microphone capture timing, AI speech recognition and hardware power states require separate tests.

## Try the wearable

<!-- wearable-demo -->

1. Connect the modeled phone. Press and hold the pendant button for at least 300 ms. The LED turns on and the microphone opens. Release after a few seconds. The last clip commits, the microphone closes and the assistant returns its modeled timer reply.
2. Tap once, then hold for at least 300 ms within 1.2 seconds. Release to leave memo capture running. Tap again to stop. Two taps followed by a hold selects extended capture instead. Both record locally and do not send live assistant audio.
3. Select **Request last clip** before granting sync. The owner denies access. Tap three times, then hold and release to grant the current phone access. Request the clip again and play the actual PCM decoded from the committed IMA blocks. A new recording, local stop or peer replacement revokes the grant.
4. Disconnect the phone during push-to-talk. Observe local capture continue and the final assistant outcome become pending. Try link congestion and an absent assistant reply to see how the same owner handles delivery failure and timeout. Reconnect for another command.
5. Clear **Sufficient battery power** during capture or select **Microphone timeout** to see capture terminate. Restore power and try again. **Cancel** discards an uncommitted tail while retaining previously committed batches. Use **Restart device** to reopen modeled flash in a fresh instance, then connect, grant sync and retrieve the last clip with a durable terminal record. Restart during capture drops the staging buffer and the unfinished command.

The LED and **Microphone** readout show the actual capture lifecycle. When idle, the microphone remains closed. **Advance 1 minute** advances the modeled device clock; an idle owner performs no sample work and a reply deadline can expire. A new deliberate button action wakes the application behavior. On Nordic, idle CPU execution uses the native tickless RTC path. The browser illustrates these waits and wake events without representing hardware sleep residency or current.

## How the application is composed

| Responsibility | Component |
| --- | --- |
| Button gestures, recording modes, feedback and reply policy | [Voice wearable app](../../app/voice-wearable/src/lib.rs), [gesture recognizer](../../app/voice-wearable/src/gesture.rs) |
| Ordered 320-sample blocks and IMA encoding | [Audio HAL](../../hal/audio/) |
| Durable records, clip cursors and history validation | [Recording service](../../service/recording/) |
| Authenticated peer, transfer and history requests | [Connectivity service](../../service/connectivity/) |
| Button, LED, battery, microphone and raw flash | [HALs](hardware.md) selected by the profile |

The application supplies its recording and command policy. Device ownership, cancellation and native resource retirement belong to the HALs. The [browser fixture](../../tests/browser/wearable-demo/) operates at the portable application and peer boundaries, using modeled PCM capture and flash. The native app runtime, scheduler and radio are qualified separately.

## Run the firmware example

From the NXRS root after [host setup](getting-started.md), run the actual portable product scenarios:

```sh
cargo test --locked -p nxrs-voice-wearable
```

The [NuttX SIM example](../../app/voice-wearable/README.md) runs the ordinary firmware command with a file-backed microphone, native button and LED and raw flash models. Its independent runner verifies encoded audio bytes and final sample counts. Build the Nordic reference application with:

```sh
cargo nxrs build voice_wearable-nrf5340
```

See the [voice wearable README](../../app/voice-wearable/README.md) for the full runtime and storage contract and board qualification, or [device emulation](emulation.md) for the trade-offs between test levels.
