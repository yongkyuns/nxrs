# NXRS examples

The applications below demonstrate how the same portable Rust interfaces can support real devices or modeled inputs. Explore the live browser demos to understand their behavior, then follow the linked source when adapting an application to your own hardware.

## Interactive applications

<div class="example-index">

- [<span class="task-icon" aria-hidden="true">📍</span>**Motion Tracker**](motion-tracker.md)

  Sensor acquisition, a touchscreen, recorded navigation and paired BLE export.

- [<span class="task-icon" aria-hidden="true">📷</span>**Home Cam**](home-cam.md)

  Camera capture, JPEG encoding and video streaming.

- [<span class="task-icon" aria-hidden="true">⌚</span>**Smartwatch**](smartwatch.md)

  Health readings, touch gestures, alarms and paired notifications.

- [<span class="task-icon" aria-hidden="true">🎙️</span>**Voice wearable**](voice-wearable.md)

  Recording, offline storage and paired voice transfer.

</div>

For physical Motion Tracker hardware, follow the [CoreS3 and M135 setup](../../docs/m5stack-cores3.md). [Device emulation and simulation](emulation.md) explains the modeled boundaries in these demos.

<span id="choose-an-example-by-task"></span>

## Basic firmware

The tutorials use the [basic-firmware package](../../examples/basic-firmware/) and independent Cargo applications. Begin with [Getting started](getting-started.md), [Building for NuttX](firmware.md), and [Blinky](blinky.md). The [worker tutorial](worker.md) covers standard Rust threads and channels.

## Controller application

[Build a controller](controller.md) demonstrates typed commands, completion and shutdown using an LED. [Observe a PWM output](pulse-controller.md) adds timed output and readback. The [Simulated Matter light](../../examples/matter-led/README.md) connects a similar output to Home Assistant.

<span id="exercise-overload-and-shutdown"></span>
<span id="test-a-reusable-software-capability"></span>

## Standard-library recipes

[app/std-demo](../../app/std-demo/) contains focused examples for collections, ownership, channels, synchronization and deadlines. The [Rust APIs and I/O guide](standard-library.md) shows how to run them, and the [recipe reference](../../docs/std-demo-and-ao-stress.md#the-curated-recipes) lists individual cases.

<span id="experimental-iot-camera"></span>

<span id="iot-application-structure"></span>

## IoT camera

The [Home Cam source](../../app/home-cam/) contains the physical camera application. Its [media delivery contract](../../docs/camera-detection-delivery.md) and [Matter integration guide](../../gateway/matter/integration.md) describe integration with clients and gateways.

<span id="navigation-and-service-composition"></span>

<span id="add-a-second-sensor-on-cores3"></span>
<span id="microduck-controller"></span>

## Other repository applications

- [Event-driven demo](../../docs/event-driven-demo.md) demonstrates named acquisition and reusable service composition.
- [Dual-IMU demo](../../app/dual-imu-demo/) exercises two independent sensor sessions. Follow [Add a second sensor on CoreS3](device-configuration.md#add-a-second-sensor-on-cores3) for the profile and wiring.
- [Microduck](../../app/microduck/README.md) runs a walking policy on host, firmware and processor-in-the-loop targets. Its [PIL fixture](../../tests/microduck-pil/README.md) connects the physical controller to a host dynamics model.

<span id="tests-and-benchmarks"></span>

For tests and benchmark workloads, see [Testing and troubleshooting](testing.md) and [Measure firmware resources](measure.md).
