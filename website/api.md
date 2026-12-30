# Rust API reference

Use this catalog to find the NXRS library that owns an operation. Open its
Rustdoc for signatures, error and lifecycle contracts, implementations, and
source. If you’re deciding which interface to use, start with
[Interfaces and APIs](guide/overview.md#interfaces-and-apis-choose-the-rust-boundary).

## Find an API

Use the site’s header search for guides and library names. To find a symbol
such as `Led` or `Reconnector`, open a library below and search in Rustdoc.

Declare the dependency using its Cargo package name. For example, the
`led` crate exposes `led::Led` in Rust. Packages with hyphens use
underscores in their Rust library names, such as `media-recording`
(`media_recording`). The catalog shows both names when they differ.

<!-- api-catalog -->

## Coverage and features

These pages document the website's source revision using the pinned Rust toolchain on a host, with capability bindings unselected. Product profiles supply actual hardware bindings and device instances; acquisition still reports resource availability and initialization errors. See [Profiles and overlays](guide/profiles.md) and [Testing and debugging](guide/testing.md) for target configuration and qualification.

This reference retains Cargo default features, including messaging channels.
The catalog lists any additional features selected for each library from the
Rustdoc build record. Check the package’s own feature requirements before
using a feature-gated API in your application.

The named devices available through `device` follow the selected product profile. Capability `construction` modules serve device catalogues and qualification; applications use the catalogue's device accessors and the capability APIs. Detector model features and diagnostic probes are not enabled in this view. Private provider and build-tooling interfaces are outside the public catalog.

## NuttX resource interfaces

The following resource types are compiled specifically for NuttX. Read their contracts and implementation alongside [NuttX device access](../docs/nuttx-device-access.md):

| Resource type | Contract and source |
| --- | --- |
| `i2c::Bus` | [I²C adapter](../driver/i2c/README.md) · [bus implementation](../driver/i2c/src/platform/nuttx/bus.rs) |
| `spi::Device` | [SPI adapter](../driver/spi/README.md) · [device implementation](../driver/spi/src/platform/nuttx/device.rs) |
| `gpio::Interrupt` | [GPIO adapter](../driver/gpio/README.md) · [interrupt implementation](../driver/gpio/src/platform/nuttx/interrupt.rs) |

[Drivers and HALs](guide/hardware.md) explains when to use these resource adapters, a chip protocol, or a capability. Their presence in source does not establish physical-device qualification; use the owning component's target tests and hardware evidence.
