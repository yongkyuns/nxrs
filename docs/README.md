# Documentation

Use these engineering references to find where an interface belongs, how a target is configured, and what a test actually establishes. For a step-by-step task, start in the [user guide](../website/guide/start-here.md). For Rust types and methods, use the [API catalog](../website/api.md).

## Framework and development

| Reference | Contents |
| --- | --- |
| [Architecture](architecture.md) | Components and source ownership |
| [Build system](build-system.md) | Applications, profiles, toolchains, and outputs |
| [Rust std on NuttX](nuttx-std.md) | Standard-library and target integration |
| [Upstream patchsets and provenance](upstream-patchsets.md) | Downstream dependency changes, build receipts, and opt-in compiler experiments |
| [HAL architecture](hal-platform-architecture.md) | Capability APIs and implementation boundaries |
| [NuttX device access](nuttx-device-access.md) | Native resources and Rust access |
| [Peripheral composition](peripheral-composition.md) | Devices, resources, aliases, and overlays |
| [Static-device composition](static-device-composition.md) | Device identity and ownership |
| [Event communication](concurrency-event-communication.md) | Delivery, execution, and lifecycle |
| [Editor setup](editor-setup.md) | Local Rust and native tooling |
| [Security](security.md) | Trust boundaries and deployment requirements |

## Performance and comparisons

Start with the [performance guide](../website/guide/performance.md) to choose a measurement. These summaries answer different questions:

| Question | Reference |
| --- | --- |
| How do delivery, RAM and deadlines compare with Zephyr and Embassy? | [RTOS comparison results](rtos-comparison.md) |
| How do bounded std inboxes work, and where does their cost come from? | [Bounded channels](std-channel-performance.md) |
| How does using Rust std affect flash, RAM and failure behavior? | [Rust std qualification](rust-std-overhead.md) |
| How do I detect allocation, retention and stack pressure? | [Rust allocation](memory-qualification.md), [NuttX heap and stacks](nuttx-memory-qualification.md) |
| Where are sections, allocations and task stacks at a captured lifecycle point? | [Memory Explorer](../tools/memory-explorer/README.md) |
| How should I test progress, recovery and portability? | [Evaluation method](rtos-characterization.md) |
| How do detection and video perform together? | [PICO performance report](camera-pico-performance.md) |
| How accurate are the evaluated person detectors? | [Pretrained detector comparison](camera-detector-alternatives.md) |
| Which commands should I run? | [Test and fixture index](../tests/README.md) |

Host checks, target builds, emulator execution and physical observations establish different things. Each result identifies its scope. The [NuttX simulator](nuttx-sim.md) and [QEMU](nuttx-qemu.md) references explain the execution fixtures.

## Historical measurements

Original studies are in [history/](history/) and linked from the current result summaries. Earlier design work and test campaigns remain available through the precise source revisions cited in each reference. Use the active contracts above for implementation decisions.

## Application-specific notes

Find runnable projects in the [examples guide](../website/guide/examples.md). These references explain the integrations in more detail.

| If you want to… | Read |
| --- | --- |
| See how a sensor application connects its components | [Event-driven application](event-driven-demo.md) |
| Measure Microduck policy compute on a standalone CoreS3 | [Microduck controller](../app/microduck/README.md) |
| Connect a physical CoreS3, pair a phone, or provide satellite assistance | [CoreS3 setup](m5stack-cores3.md) and [Tracker relay](../tools/tracker-map/README.md) |
| Follow camera frames and detection events to a viewer | [Camera delivery](camera-detection-delivery.md) and [Native camera clients](client-camera-architecture.md) |
| Try Matter with no board | [Switch a simulated light from Home Assistant](../website/examples/matter-led/README.md) |
| Connect a camera to Matter | [Camera integration](../gateway/matter/integration.md) and [Bridge configuration](../gateway/matter/README.md) |
| Check controller compatibility and production requirements | [Matter validation](../gateway/tests/matter/README.md) and [Camera conformance](../gateway/tests/matter/conformance.md) |

For peripheral changes, see the [composition qualification checklist](peripheral-composition-plan.md).
