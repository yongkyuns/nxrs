# Bounded Protobuf generation

How can a capability define messages that another application can decode without
sharing its Rust implementation? Keep a standard `.proto` schema with that
capability and generate the Rust types using micropb. Peers can generate their
own types from the same schema with their language's Protobuf compiler.

The generator is a host tool. It requires `protoc` on `PATH` or the `PROTOC`
environment variable, and generates Rust source with micropb 0.8.0. Repeated,
string and byte fields use fixed-capacity ArrayVec containers. A TOML file beside
the schema declares each capacity using the micropb-gen configuration format.
A schema with an unspecified repeated-field capacity fails generation.

For a new capability with a schema at `service/example/proto/message.proto`:

```sh
cargo run --locked -p nxrs-protobuf-codegen -- both \
  service/example/proto/message.proto service/example/src/generated.rs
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
The generated Rust file can be checked in and validated by regenerating into a
temporary file and comparing it in CI. Firmware builds require no host generator.

[Motion Tracker sensor export](../../service/telemetry/README.md#protobuf-sensor-export)
uses this workflow for a real bounded telemetry protocol.

For the browser tracker peer, generate the offline decoder with the pinned
JavaScript tools. From the repository root:

```sh
pnpm --dir tools/protobuf-codegen/browser install --frozen-lockfile
tools/protobuf-codegen/browser/generate.sh service/telemetry/proto/sensor.proto \
  tests/browser/tracker-demo/sensor.pb.mjs
```

For the iPhone, use `protoc-gen-swift` from the SwiftProtobuf 1.29.0 release:

```sh
protoc -I service/telemetry/proto --swift_out=clients/ios/Sources/NxrsTrackerCore \
  service/telemetry/proto/sensor.proto
```

The generated bindings are versioned with the schema. Browser runtime assets do
not fetch a decoder or library from the network.
