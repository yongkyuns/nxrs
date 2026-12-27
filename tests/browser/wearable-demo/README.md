# Wearable browser fixture

Build from the repository root with the pinned Rust toolchain:

```sh
rustup target add wasm32-unknown-unknown
cargo build --locked -p nxrs-wearable-browser --target wasm32-unknown-unknown --release
node --test tests/browser/wearable-demo/verify.mjs
```

The website installs the generated module once and uses the same browser shell for both guides. `website/build.py --wearable-artifact PATH` accepts an alternate Cargo output. The Website workflow builds the module directly from current source before executing the tests and building the site.

The Rust fixture runs `Watch`, `Alerts`, `Health`, `Summary`, `Gesture` and `Voice` from their owning crates. The existing native test panel supplies the RGB565 frame. A bounds-checked NOR model enforces program/erase geometry and 1-to-0 writes. An authenticated-generation mock receives product operations above the transport boundary. A simulated clock supplies ordered observations and advances deadlines. The fixture runs in one browser thread and keeps its raw storage in memory for the page lifetime. Restart device creates a new WASM instance, copying only the modeled NOR bytes before the recording owner opens its history. The watch restores retained summaries. Voice recovers the last clip with a valid terminal record, including a retained partial clip. An interrupted capture loses its uncommitted staging buffer; the previous completed clip stays readable after fresh local consent. It does not run the native device workers, NuttX scheduler, PHY, TLS handshake or power-management hardware. The native product tests and NuttX SIM examples cover those lower boundaries where supported.

The voice input is mono, little-endian PCM16 at 16 kHz, generated from the original phrase “Set a timer for five minutes.” The microphone model delivers 320-sample blocks then silence. Audio playback comes from the real IMA decoder after the owner authorizes a history request. No browser microphone, external assistant or network service is needed.

The WebAssembly ABI belongs to this fixture. The two app APIs stay in Rust. The browser presents model inputs and outputs and never implements the gesture or recording state machines.
