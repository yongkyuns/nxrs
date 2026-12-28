# Native client dependencies

The `Native` Swift package embeds the WebRTC M155 XCFramework distributed by
[stasel/WebRTC release 155.0.0](https://github.com/stasel/WebRTC/releases/tag/155.0.0).
It is a community-built binary, **not an official Google or Apple binary SDK**.
The package pins the release URL and SHA-256
`cb9adacf2d6bbf598d1d9e3e6c16d8fb97ca987b5b697746891828f9dc068ffe`,
as specified by that release's Package.swift. SwiftPM verifies it at download.
The core package does not download or link this framework.

[Upstream WebRTC](https://webrtc.googlesource.com/src/) is BSD-licensed and includes
additional third-party notices and a patent grant. Preserve upstream LICENSE,
PATENTS and third-party notices for the exact shipped build; the wrapper
repository's license alone is not a substitute. The framework's binary origin,
linked codecs, privacy manifest/signature, distribution notices and App Store
requirements remain release-review gates. No legal/distribution clearance is
claimed by a successful test build. A reproducible source build can replace this
binary without changing the app/API contracts.

MediaMTX 1.21.2 in the reference tests is MIT-licensed. Its platform-specific
release archives are checksum-pinned in `ci/dependencies.json` and the gateway
reference lock. FFmpeg is a test-host dependency; its exact reported build is not
a pinned encoder distribution for a product. No camera footage or binary SDK is
committed to this repository.

Motion Tracker uses [SwiftProtobuf 1.29.0](https://github.com/apple/swift-protobuf/tree/1.29.0)
(BSD-3-Clause) in `NxrsTrackerCore` for its shared telemetry schema. The
generated Swift binding and the package revision are checked in. The camera
core does not link SwiftProtobuf.

The optional voice-enabled Motion build uses
[Cactus 4.2.2](https://huggingface.co/Cactus-Compute/cactus),
[Whistle](https://huggingface.co/Cactus-Compute/whistle), and
[Needle 3](https://huggingface.co/Cactus-Compute/needle3) (Apache-2.0).
`ci/prepare_voice.py` pins the exact upstream revisions and file hashes,
including the runtime license copied into the application bundle. The
prebuilt runtime declares iOS 27.2. NXRS also links the archive for iOS 27.0
and verified model inference on iOS 27.0.1; the linker warning remains visible. It is
not linked into standard Motion builds. Parakeet v3 and Sherpa-ONNX are
comparison-only dependencies.
