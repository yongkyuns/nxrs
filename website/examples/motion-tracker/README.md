# Motion Tracker demo assets

`assets.tar.gz` supplies the generated files for the
[Motion Tracker tutorial](../../guide/motion-tracker.md). The site build
extracts a fixed set of assets and copies the current browser demo source.
It records the archive and firmware hashes in `build-report.json`.

The firmware was built with `esp32s3-esp-emu-tracker` and the H4 dashboard
startup, with `NXRS_TARGET_C_FLAGS=-DTRACKER_DEMO_AUTOSTART` to start the
tracker alongside NSH. The bundle records these inputs.

| Input | Revision or SHA-256 |
| --- | --- |
| NXRS application source revision | `fe325b54769d1cfc763e790aafbcb12564dbddfc` |
| NuttX | `4268617f28ad0ed7e900a081ea1b33c9347458b3` |
| NuttX Apps | `3c772ea35b9245972e18999828f7b533e6fc57cc` |
| Merged flash image | `f1b96eeb113c03f66ed7716c8dfbe80204dfed324dca5389c7a9a177753a7007` |
| Patched ESP-EMU 1.2.0 Wasm | `e135483ec20bee5794b6aaa6f242642dd17dedf6a9a7cd2f8532959c3c9ac39d` |
| Mbed TLS peer Wasm (Emscripten 4.0.22) | `37f54af2ade0678aa9d0f98e0ef759a76ded70cdd1f1da8a8e92e1d90ff752d5` |

Follow the [firmware and emulator build](../../../tests/browser/esp32s3-preemption/README.md#motion-tracker-ble-pairing)
and [browser package instructions](../../../tests/browser/tracker-demo/README.md).
Pass `website/examples/motion-tracker/assets.tar.gz` as the last argument to
`tools/build-tracker-browser-demo.sh` to refresh the assets. Verify the static
bundle and the generated site before publishing changes to the demo.
