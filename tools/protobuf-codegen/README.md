# Bounded Protobuf generation

How can a capability define messages that another application can decode without
sharing its Rust implementation? Keep a standard `.proto` schema with that
capability and generate the Rust types using micropb. Peers can generate their
own types from the same schema with their language's Protobuf compiler.

The generator is a host tool using a pinned, packaged `protoc` compiler and
micropb 0.8.0. Set `PROTOC` to override the compiler for an explicit experiment. Repeated,
string and byte fields use fixed-capacity ArrayVec containers. A TOML file beside
the schema declares each capacity using the micropb-gen configuration format.
A schema with an unspecified repeated-field capacity fails generation.

For a new capability with a schema at `service/example/proto/message.proto`:

```sh
cargo run --locked -p nxrs-protobuf-codegen -- both \
  service/example/proto/message.proto target/message.rs
```

Use `encode` or `decode` when only one direction is needed. Declare the matching
runtime features in the owning crate. For example, an encoder with 64-bit fields
and fixed-capacity collections uses:

```toml
micropb = { version = "=0.8.0", default-features = false, features = ["encode", "enable-64bit", "container-arrayvec-0-7"] }
arrayvec = { version = "0.7", default-features = false }
```

Enable `decode` and `nesting-limit` when decoding untrusted Protobuf data. Use
`MessageEncode` and `PbEncoder` with an explicitly sized caller-owned byte slice.
The protocol owner sets the maximum message size, stream framing, admission and
version negotiation. Keep storage bounded when parsing incoming messages.
For encode-only firmware protocols, add the shared Cargo adapter and build
dependency to the capability manifest:

```toml
[package]
build = "../../tools/protobuf-codegen/cargo/encode.rs"

[build-dependencies]
nxrs-protobuf-codegen = { path = "../../tools/protobuf-codegen" }
```

The adapter compiles the capability’s `proto/*.proto` files together into
`OUT_DIR/messages.rs`. This supports imports between the capability’s schema
files. Include the generated module with
`include!(concat!(env!("OUT_DIR"), "/messages.rs"))`. Cargo tracks changes to
the schema directory and compiler override, and fails when no schema remains. Generated firmware Rust belongs in
build output. The host compiler and generator never enter the target binary.

[Motion Tracker sensor export](../../service/navigation/README.md#protobuf-sensor-export)
uses this workflow for a real bounded telemetry protocol.

For the browser tracker peer, generate the offline decoder with the pinned
JavaScript tools. From the repository root:

```sh
pnpm --dir tools/protobuf-codegen/browser install --frozen-lockfile
tools/protobuf-codegen/browser/generate.sh service/navigation/proto/sensor.proto \
  tests/browser/tracker-demo/sensor.pb.mjs
```

For the iPhone, use `protoc-gen-swift` from the SwiftProtobuf 1.29.0 release:

```sh
protoc -I service/navigation/proto --swift_out=clients/ios/Sources/NxrsTrackerCore \
  service/navigation/proto/sensor.proto
protoc -I service/navigation/proto --swift_out=clients/ios/Sources/NxrsTrackerCore \
  service/navigation/proto/position.proto
protoc -I service/logging/proto --swift_out=clients/ios/Sources/NxrsTrackerCore \
  service/logging/proto/log.proto
```

The bundled browser decoder and Swift peer source are checked-in client
distribution inputs so the offline demo and ordinary Swift/Xcode builds work
without a local Protobuf compiler. Regenerate these peer artifacts when the
schema changes; the independent peer tests verify the shared wire contract.
