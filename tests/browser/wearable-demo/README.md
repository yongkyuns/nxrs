# Wearable browser fixture

Build from the repository root with the pinned Rust toolchain:

```sh
rustup target add wasm32-unknown-unknown
cargo build --locked -p nxrs-wearable-browser --target wasm32-unknown-unknown --release
node --test tests/browser/wearable-demo/verify.mjs
```

The website installs the generated module once and uses the same browser shell for both guides. `website/build.py --wearable-artifact PATH` accepts an alternate Cargo output. The Website workflow builds the module directly from current source before executing the tests and building the site.

The Rust fixture runs `Watch`, `Alerts`, `Health`, `Summary`, `Gesture` and `Voice` from their owning crates. The existing native test panel supplies the RGB565 frame. A bounds-checked NOR model enforces program/erase geometry and 1-to-0 writes. An authenticated-generation mock receives product operations at the application boundary. The same phone record assembly uses the connectivity service's maximum history chunk size, validates record identity and offset, and consumes one chunk per 40 ms of scenario time. The interval makes interruption and resume reproducible. It is an input to the test, independent of physical BLE throughput. Each new authenticated generation needs fresh local consent.

The watch model supplies 25 Hz three-axis acceleration, angular rate and an optical waveform with a DC level, pulse harmonic, motion artifact and contact loss. The temperature observation arrives every second when contact is present. The independent phone decodes the actual transferred summary fields and preserves their validity flags. Change motion, pulse rate or contact to exercise the health estimator and record missing data. The source is synthetic and deterministic, with no medical accuracy claim.

The voice input is mono, little-endian PCM16 at 16 kHz, generated from the original phrase “Set a timer for five minutes.” The microphone model delivers 320-sample blocks then silence. The phone validates live sample offsets, decodes the actual IMA payload into its waveform, and accepts a complete history clip only after checking the terminal record. Audio playback is the received decoded PCM. The assistant sends a controlled timer reply. No browser microphone, external assistant or network service is needed.

Restart device creates a new WASM instance, copying only the modeled NOR bytes before the recording owner opens its history. The independent browser phone retains already received summaries and decoded audio for the page lifetime. An interrupted capture loses its uncommitted staging buffer. The previous completed clip remains readable after new local consent. The browser does not execute native workers, NuttX scheduling, BLE/TLS framing, or power-management hardware. The [Renode wearable qualification](../../nuttx-std/renode/README.md#authenticated-wearable-ble) executes the native Nordic paths with an independent actual TLS peer.

The WebAssembly ABI belongs to this fixture. The app APIs stay in Rust. The browser displays model inputs and consumer outputs without implementing the gestures, health estimator or recording owner.
