# Why NXRS?

A controller should be able to keep its command handling, storage and networking when a board changes. NXRS provides a Rust firmware development environment on NuttX. Application behavior stays in ordinary Rust, while profiles select supported hardware and native configuration.

## Why NuttX

[NuttX](https://nuttx.apache.org/docs/latest/) supplies POSIX APIs, scheduling and board drivers. NXRS integrates Rust `std` with those interfaces, so firmware can share thread, file and socket code with host applications. The [integration reference](../../docs/nuttx-std.md) explains the target patches and ABI tests.

## Ordinary Rust concurrency

Use synchronous functions for work that can complete in the caller. Give an independently progressing owner a worker with a bounded inbox, one blocking wait point and explicit stop/join behavior. [Services and concurrency](services.md) demonstrates the pattern. Stack usage, latency and scheduling require measurement on the intended target.

## Reusable components and configuration

Drivers implement device protocols, HALs manage capabilities, services own reusable policy, and applications construct their components in `main()`. Profiles select device instances, native resources and implementations. [Architecture overview](overview.md) explains these boundaries.

## Design choices and their costs

| Choice | Consequence |
| --- | --- |
| Standard Rust APIs | Reuse host software where supported; check target ABI and resources |
| Cargo and profiles | Share application code across supported configurations; qualify each hardware binding |
| Explicit workers and bounded messages | Trace ownership, progress and overload; budget stacks and queue storage |
| Private native bindings | Localize ABI changes; test callback lifetime and native cleanup |

NXRS requires a board that can afford NuttX and the chosen workload. A smaller cooperative runtime may suit a device with tighter resources. See [Performance and memory](performance.md) for measurement methods and [Current status](status.md) for tested environments.

## What portability promises

An application depends on a typed capability contract. A selected profile supplies a supported implementation, and an absent optional device reports unavailable. Mock and simulation profiles are explicit. See [Required and optional devices](profiles.md#required-and-optional-devices).

## Keep the application in control

The application owns startup, product policy, fault response and shutdown. Begin with [Your first application](first-application.md) or the [application design guide](designing-applications.md).
