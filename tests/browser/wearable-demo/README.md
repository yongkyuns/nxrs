# Wearable browser fixture

Build from the repository root with the pinned Rust toolchain:

```sh
rustup target add wasm32-unknown-unknown
cargo build --locked -p nxrs-wearable-browser --target wasm32-unknown-unknown --release
node --test tests/browser/wearable-demo/verify.mjs
```

The website installs the generated module once and uses the same browser shell for both guides. `website/build.py --wearable-artifact PATH` accepts an alternate Cargo output. The Website workflow builds the module directly from current source before executing the tests and building the site.

The Rust fixture runs `Watch`, `Alerts`, `Health`, `Summary`, `Gesture` and `Voice` from their owning crates. The existing native test panel supplies the RGB565 frame. A bounds-checked NOR model enforces program/erase geometry and 1-to-0 writes. An authenticated-generation mock receives product operations at the application boundary. The same phone record assembly uses the connectivity service's maximum history chunk size, validates record identity and offset, and consumes one chunk per 40 ms of scenario time. The interval makes interruption and resume reproducible. It is an input to the test, independent of physical BLE throughput. Each new authenticated generation needs fresh local consent.

The watch replays measured acceleration, blood volume pulse (BVP) and skin temperature from an anonymized GalaxyPPG participant. It uses three 60-second excerpts at 25 Hz, with a discontinuity at scenario changes and loop boundaries. Skin contact and device availability remain controllable fault inputs. The E4 recording has no gyroscope measurements; Health uses the measured acceleration and BVP. The independent phone decodes the actual transferred summary fields and validity flags.

The data are adapted from Sangjun Park, Dejiang Zheng and Uichin Lee, [GalaxyPPG, version 1.0.0](https://doi.org/10.5281/zenodo.14635823), [CC BY 4.0](https://creativecommons.org/licenses/by/4.0/). The 90,000-byte fixture contains only P02 E4 signals, with relative time, converted acceleration units and linear interpolation to the common 25 Hz clock. Excerpts begin 20 seconds into baseline, 20 seconds into walking, and 40 seconds into the post-jogging rest interval (`rest-5`). To regenerate it from the official archive, run `python3 tests/browser/wearable-demo/prepare-wrist.py /path/to/Dataset/P02`. The converter verifies the input hashes.

The default voice input is mono PCM16 at 16 kHz, generated from the phrase “Set a timer for five minutes,” followed by silence. The alternate live source uses browser microphone permission and a 16 kHz AudioWorklet, transferring ordered 320-sample blocks into the same voice owner. Eight in-flight blocks bound delivery; a stalled or interrupted source reports capture failure. The browser releases its microphone stream on stop or restart. The independent phone validates sample offsets, decodes the actual IMA payload for its waveform, and accepts a complete history clip after checking the terminal record. Playback uses the received decoded PCM. The timer reply is a controlled mock, disabled by default with live speech. No external assistant or network service receives the audio.

Restart device creates a new WASM instance, copying only the modeled NOR bytes before the recording owner opens its history. The independent browser phone retains already received summaries and decoded audio for the page lifetime. An interrupted capture loses its uncommitted staging buffer. The previous completed clip remains readable after new local consent. The browser does not execute native workers, NuttX scheduling, BLE/TLS framing, or power-management hardware. The [Renode wearable qualification](../../nuttx-std/renode/README.md#authenticated-wearable-ble) executes the native Nordic paths with an independent actual TLS peer.

The WebAssembly ABI belongs to this fixture. The app APIs stay in Rust. The browser displays model inputs and consumer outputs without implementing the gestures, health estimator or recording owner.
