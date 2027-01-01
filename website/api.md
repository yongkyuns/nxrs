# Rust API reference

Find the NXRS library that provides the operation you need. Open its Rustdoc
for types, functions, error and lifecycle contracts, examples, and source.

Applications typically use [Device selection](#api-group-devices),
[Capability APIs](#api-group-capabilities), and
[Reusable services](#api-group-services). Hardware developers can also use
[Chip protocols](#api-group-drivers) and
[Hardware resource adapters](#api-group-resources). This reference is generated
on a host; actual device availability follows the [product profile](guide/profiles.md).

## Find an API

Search the website for a library name. Inside Rustdoc, press `/` and enter
a symbol such as `led::Led` or `connectivity::Session`. Declare dependencies
using their Cargo package names, shown alongside the Rust library names.

<!-- api-catalog -->

## Coverage and features

The public API build rejects undocumented items and broken Rustdoc links.
This reference uses the pinned Rust toolchain on a host with capability
bindings unselected. Product profiles supply native hardware bindings and
named device instances. Use the profile and the component's target tests to
determine hardware availability, timing, and resource limits.

The build keeps Cargo default features and selects the additional documented
software features shown in the catalog. Device catalogue accessors vary by
profile. Construction modules serve device catalogues and qualification;
applications use named devices and portable capability APIs. Detector model
features and optional diagnostic probes are excluded.

## NuttX resource interfaces

Native NuttX resource types are available when building on NuttX. Read their
contracts alongside [NuttX device access](../docs/nuttx-device-access.md):

| Resource | Native implementation |
| --- | --- |
| `i2c::Bus` | [I²C adapter](../driver/i2c/README.md) · [Bus](../driver/i2c/src/platform/nuttx/bus.rs) |
| `spi::Device` | [SPI adapter](../driver/spi/README.md) · [Device](../driver/spi/src/platform/nuttx/device.rs) |
| `gpio::Interrupt` | [GPIO adapter](../driver/gpio/README.md) · [Interrupt](../driver/gpio/src/platform/nuttx/interrupt.rs) |
| `adc::Adc` | [ADC device access](../driver/adc/src/platform/nuttx/mod.rs) |
| `pwm::Output` | [PWM device access](../driver/pwm/src/platform/nuttx/mod.rs) |

For practical tasks, see [Getting started](guide/getting-started.md),
[Drivers and HALs](guide/hardware.md), or [Services](guide/services.md).
[Testing and debugging](guide/testing.md) covers target qualification.
[Interfaces and APIs](guide/overview.md#interfaces-and-apis-choose-the-rust-boundary)
explains how the layers fit together.
