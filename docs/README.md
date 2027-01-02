# Engineering documentation

Use these references when implementing or reviewing firmware, integrating a
new target, or reproducing a measurement. Start with the guide that matches
your task.

| Start here | What you need |
| --- | --- |
| 🚀 [Getting started](../website/guide/getting-started.md) | First application and development tools |
| 🧭 [Architecture overview](../website/guide/overview.md) | Portable interfaces and component hierarchy |
| 🔌 [Platforms and qualification](../website/guide/status.md) | Board hardware, starting profiles and test evidence |
| 🛠️ [Configure and build](../website/guide/profiles.md) | Target selection, profiles and overlays |
| 📚 [Rust API catalog](../website/api.md) | Public types, interfaces and methods |
| 🧪 [Testing and troubleshooting](../website/guide/testing.md) | Test environments and troubleshooting |
| [Measure firmware resources](../website/guide/measure.md) | Inspect linked memory and capture runtime measurements |
| 📊 [RTOS performance comparisons](../website/guide/design-tradeoffs.md) | Measured latency, memory and deadline comparisons |

<span id="framework-and-development"></span>

## Architecture and build

- [Architecture](architecture.md) — component ownership and embedded execution requirements.
- [HAL architecture](hal-platform-architecture.md) — provider isolation, portable APIs and native adapters.
- [Device composition](peripheral-composition.md) — resources, overlays, canonical instances and qualification.
- [Concurrency and messaging](concurrency-event-communication.md) — readiness, ownership, bounded delivery and shutdown.
- [Build system](build-system.md), [profile settings](profile-settings.md) and [Rust std integration](nuttx-std.md).
- [Upstream dependency patches](upstream-patchsets.md) and [editor setup](editor-setup.md).

## Hardware and execution

- [NuttX device access](nuttx-device-access.md) — native driver interfaces and descriptor lifetime.
- [CoreS3 navigation and display](m5stack-cores3.md) and [microphone](cores3-microphone.md).
- [Native syslog](../hal/syslog/README.md).
- [Emulation and browser execution](emulation.md) — NuttX SIM, QEMU and browser thread support.

<span id="performance-and-comparisons"></span>

## Performance and qualification

Start with [Performance and memory](../website/guide/performance.md) to choose measurements.
The references keep results scoped to their tested firmware and workload.

- [Rust std overhead](rust-std-overhead.md), [RTOS comparison](rtos-comparison.md), [channel performance](std-channel-performance.md) and [firmware footprint](rust-std-footprint.md).
- [Memory measurement](memory-qualification.md), [NuttX diagnostic capture](nuttx-memory-qualification.md) and [Memory Explorer](../tools/memory-explorer/README.md).
- [Evaluation method](rtos-characterization.md) and the [test index](../tests/README.md).

<span id="application-specific-notes"></span>

## Applications and deployment

- [Examples](../website/guide/examples.md) — runnable firmware and demos.
- [Portable services](portable-services.md) and [event-driven application](event-driven-demo.md).
- [Motion Tracker](../app/motion-tracker/README.md), [navigation service](../service/navigation/README.md) and [relay](../tools/tracker-map/README.md).
- [Signed firmware updates](firmware-updates.md), [security requirements](security.md) and [SSH maintenance](dropbear-ssh.md).

## Camera and smart home

- [Camera delivery](camera-detection-delivery.md) and [native clients](client-camera-architecture.md).
- [Camera performance and detector evaluation](camera-performance.md).
- [Matter integration](../gateway/matter/integration.md) and [gateway setup](../gateway/matter/README.md).

<span id="historical-measurements"></span>

## Historical evidence

See the [design archive](design-history.md), [original studies](history/) and
[documentation artwork](assets/README.md). Use the maintained references above for
current implementation decisions.
