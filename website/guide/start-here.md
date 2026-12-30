# Guide index

Use the first three guides to take a Rust program from your computer to a NuttX shell prompt. If you already have a project, use the architecture chapters to review execution and ownership, then choose the implementation, configuration or qualification task you need.

## Get started

1. [Getting started](getting-started.md) installs the host tools and checks the Rust toolchain.
2. [Your first application](first-application.md) creates a Cargo package and runs its greeting on your computer.
3. [Building for NuttX](firmware.md) builds the same source and runs it at the NuttX shell prompt in QEMU.
4. [Build a Blinky application](blinky.md) creates an LED application, selects the hardware capability and runs it on the host and in QEMU.

The host steps work on Linux, macOS, and Windows. The QEMU walkthrough uses Ubuntu 24.04 on x86-64. You can complete these guides without a board.

## Choose your next task

<div class="path-grid">
  <a href="overview.md"><strong><span class="task-icon" aria-hidden="true">🧭</span>Understand the architecture</strong><p>Understand Rust std, runtime boundaries, device ownership and reusable services.</p></a>
  <a href="status.md"><strong><span class="task-icon" aria-hidden="true">🔌</span>Choose a target</strong><p>Check supported platform families and which capabilities have been exercised.</p></a>
  <a href="services.md#designing-an-application"><strong><span class="task-icon" aria-hidden="true">🧩</span>Design an application</strong><p>Set component boundaries, communication contracts and shutdown behavior.</p></a>
  <a href="profiles.md#configure-nuttx"><strong><span class="task-icon" aria-hidden="true">🛠️</span>Configure firmware</strong><p>Inspect native settings and select a profile for your product.</p></a>
  <a href="testing.md#troubleshooting-find-the-failing-boundary"><strong><span class="task-icon" aria-hidden="true">🧪</span>Diagnose a problem</strong><p>Find the failing boundary and choose the appropriate test environment.</p></a>
  <a href="examples.md"><strong><span class="task-icon" aria-hidden="true">▶️</span>Explore a working example</strong><p>Run a small Rust program or follow a complete application.</p></a>
</div>

## Understand the design

Start with the [architecture overview](overview.md) to see the runtime and build boundaries. [Execution models and tradeoffs](design-tradeoffs.md) compares the design with native RTOS development and cooperative Rust execution. The [hardware](hardware.md) and [concurrency](services.md) chapters explain resource ownership, communication and scheduling for implementation and review.

## Develop firmware

| If you want to… | Read |
| --- | --- |
| Use threads, time, collections, files, sockets or persistent storage | [Rust APIs and I/O](standard-library.md) |
| Add a bounded worker and shut it down cleanly | [Services and concurrency](services.md) |
| Send commands and confirm the output changed | [Build a controller](controller.md) |
| Add a peripheral or use a device capability | [Drivers and HALs](hardware.md) |
| Observe a PWM output through GPIO | [Observe a PWM output](pulse-controller.md) |
| Collect diagnostics and structured measurements | [Logging and telemetry](logging-telemetry.md) |
| Select a board, edit its settings, or inspect a build | [Configure and build](profiles.md) |

## Test and evaluate

Use [Testing and troubleshooting](testing.md) to decide what to test on the host, in an emulator, or on a board. The [device emulation guide](emulation.md) compares the available firmware execution environments and device boundaries. [Performance and memory](performance.md) links measured results and helps you choose a workload. If you already have an error, start with [Troubleshooting](testing.md#troubleshooting-find-the-failing-boundary).

## Terms you will encounter

| Term | Meaning in this guide |
| --- | --- |
| Application | Rust code that implements product behavior and connects the components it uses |
| Service | Reusable behavior with a defined interface and lifecycle; independent execution is optional |
| Capability HAL | A hardware abstraction layer that exposes a Rust interface for a subsystem and defines its resource ownership and lifecycle |
| Driver | A reusable device protocol or resource adapter used where the operation requires one |
| Board support package (BSP) | NuttX code and configuration that initialize hardware and register resources |
| Platform family | A host or board family with a default profile |
| Profile | A named set of target settings, bindings, resources, and devices |
| Overlay | An explicit modification applied while resolving a profile |
| Resource | A declared bus, endpoint, or other native resource used to construct a device |
| Device and alias | A concrete configured instance and a logical application-facing name for it |
| Build receipt | Recorded build inputs and preparation state used to validate a prepared build |

## Find a reference

Use the [Rust API reference](../api.md) for types and methods. Use the [engineering reference index](../../docs/README.md) for design contracts, target setup, and measurement reports. On the site, **Reference** groups current contracts and measurement guides, with earlier investigations in the archive.

Press `/` or use **Search** in the header. On a narrow screen, open **Documentation navigation** to switch pages or **On this page** to jump to a section.
