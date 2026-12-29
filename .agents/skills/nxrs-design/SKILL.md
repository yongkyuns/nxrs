---
name: nxrs-design
description: Design or compare consequential NXRS APIs, drivers, capability boundaries, device composition, build interfaces, concurrency, and lifecycle changes. Use when interrupt safety, ownership, invariants, ordering, or performance budgets need a decision. Keep small fixes focused.
---

# NXRS design decisions

Make the public contract and operating costs concrete before committing to a design.
Read [AGENTS.md](../../../AGENTS.md), the current implementation and callers, and the
existing document that owns the decision. Continue routine work without repeated
approval requests; ask only when an unresolved choice materially changes the result.

Use [plain language](../../../AGENTS.md#plain-language) for proposed names, examples
and decision text. Keep required technical terms precise and explain their effect.

## Establish the contract

1. State the problem in terms of an observable failure, missing capability, or
   repeated maintenance cost. Identify the callers, supported targets, current
   behavior, and what success must preserve. Keep non-goals explicit and short.
2. Collect the existing invariants and vocabulary. Separate measured facts,
   established requirements, assumptions, and still-open decisions. Use source and
   existing evidence rather than treating an attractive abstraction as a requirement.
3. Write a small caller example and failure example before choosing internals.
   Specify values/types, ownership, lifetimes, initialization, error semantics,
   ordering, cancellation, retries, timeouts, and compatibility where relevant.
4. Make resource obligations explicit: physical endpoints, buffers, allocations,
   queues/capacity, workers, stack, execution priority, deadlines, and cleanup.
   Distinguish a budget from a measurement and a capability from its qualification.

## Explore concrete alternatives

Compare two or three meaningfully different designs when the tradeoff is real.
Include extending the existing design; do not create artificial alternatives for an
obvious local change. For each option show the same normal caller, failure path,
and teardown sequence, with enough types or pseudocode to expose the differences.

| Compare | Questions to resolve |
| --- | --- |
| Contract | Which states and invalid operations can callers express? |
| Ownership | Who holds each resource, and when can it be reused? |
| Errors/order | What is accepted, completed, lost, cancelled, or retried? |
| Cost | What instructions, cycles, bus transactions, memory, workers, or waits does it add on the target? |
| Portability | Which logic is shared, and which boundary is platform-specific? |
| Change | What migrates, what stays compatible, and how is failure diagnosed? |
| Evidence | Which independent checks can distinguish correct behavior? |

Choose based on these consequences and present the decisive tradeoff plainly.
A useful boundary can have one implementation when ownership or ABI separation
justifies it. Multiple implementations alone do not justify a generic framework.
Do not introduce an executor, registry, universal driver layer, or dynamic dispatch
without a concrete need and a qualified cost model.

## Apply NXRS's established decisions

- Enforce the [embedded execution requirements](../../../docs/architecture.md#embedded-execution-requirements):
  reliability, predictable behavior, performance and low latency are hard
  requirements. Account for first use, faults and native dependencies as well as
  steady state; implementation convenience does not justify weakening them.
- Use [HAL architecture](../../../docs/hal-platform-architecture.md) and
  [NuttX access](../../../docs/nuttx-device-access.md): capability APIs remain typed
  and portable; ordinary OS work uses `std`; reusable chip protocols live in drivers.
  Rust owns behavior and lifetime. C/Objective-C translates target ABI or required
  SDK operations, not a parallel state machine or cross-platform HAL.
- Follow [static device composition](../../../docs/peripheral-composition.md#static-device-composition)
  and [peripheral composition](../../../docs/peripheral-composition.md). Profiles
  bind physical resources; catalogues import driver declarations through Cargo;
  features are additive. One permanent physical instance may have aliases, while
  acquisition has an exclusive session. Do not recreate ownership per alias.
- Follow [build system](../../../docs/build-system.md): shared host preparation owns
  validated generated inputs; Cargo adapters consume that handoff; native profile
  builds use `cargo nxrs build`. Preserve target/configuration identity, freshness,
  effective Kconfig checks, and detached-consumer behavior. Native board code owns
  electrical setup; do not add a competing pin catalogue or guessed registrations.
- Follow [concurrency](../../../docs/concurrency-event-communication.md): bounded
  typed delivery, explicit overload/loss, terminal state independent of queue
  admission, cancellation that wakes waits, and quiescent teardown. Distinguish
  accepted, ready, completed, stopped, and joined. Keep ISR work to qualified
  notification and protect fixed-priority execution from hidden blocking/spinning.
- Read subsystem-specific decisions when relevant, including
  [camera clients](../../../docs/client-camera-architecture.md) and
  [security](../../../docs/security.md). Do not extrapolate an unqualified provider
  or physical capability from a passing portable build.

## Interrupt safety across threads and cores

Apply [interrupt ownership on SMP](../../../docs/concurrency-event-communication.md#interrupt-ownership-on-smp).
Identify who may access each resource from task context and from the ISR.
Record the owning CPU and native route at registration. Initialize and publish
callback state before enabling the source. Use a qualified cross-core operation
when the native API requires execution on the owning CPU.

Local IRQ masking protects only the current core. For state shared across
cores, use single ownership with a qualified handoff, atomics with explicit
memory ordering, or an ISR-safe SMP primitive. Check preemption and lock order
so an ISR can never wait on a task it interrupted. Keep interrupt masking
bounded. Use qualified ISR-safe operations for acknowledgement, any required
timestamp capture, and bounded task notification. Defer device processing to
task context. At teardown, stop new events and synchronize with in-flight
callbacks and deferred work before releasing the route and reusing storage.
Retain ownership on failed detach. Test contention, a pending IRQ during
teardown, and reopen. On SMP, request open and close from different cores in
both directions, and verify CPU-local native operations use the recorded owner.

## First-principles performance budgets

Before implementing a driver or abstraction on a low-level or performance-sensitive
path, estimate and budget instructions and active CPU cycles per event on the
target. Count register accesses, bytes on the bus, copies, allocation, lock and
wait setup, and context switches. Multiply cycles per event by the event rate and
divide by the CPU frequency to estimate the fraction of a core. Derive bus time
from wire bytes, framing, and bus rate. Account for cache and memory stalls,
interrupts, and scheduling when estimating latency. Keep CPU time and elapsed
time separate. State assumptions, an expected range, and the limit the design
must meet.

Verify the estimate with focused regression tests and a repeatable target
measurement. Inspect optimized code for the full call path and use cycle or
instruction counters where supported. Compare equivalent behavior with matched
clocks, build settings, and workload. Cover steady state, cold-cache first use,
and representative contention where they affect the budget. Assert stable
invariants such as transaction counts in tests. Check measured latency tails
against the hardware budget. Investigate material gaps before accepting the
design.

## Firmware execution and qualification

For changes affecting hardware resources, DMA, scheduling, memory, overload or
recovery, use the relevant sections of [firmware execution](references/firmware-execution.md).
Use [firmware qualification](references/firmware-qualification.md) to select evidence
before implementing a consequential change. These are decision aids, not a second
architecture contract. Keep routine fixes local.

## Preserve and implement the decision

Update the existing owning architecture/design page with the selected contract,
why it was chosen, meaningful rejected alternatives, compatibility/migration, and
remaining qualification. Use the source map in [docs/README.md](../../../docs/README.md).
Keep historical plans clearly historical; do not create a competing architecture
page or a separate decision record for a choice already owned elsewhere. Put terms
and rationale beside the contract so later changes can find them.

Define acceptance evidence proportionate to the change: independent public-contract
fixtures, negative configuration controls, partial-start/overflow/cancel/teardown
cases, target-header checks, and physical qualification as applicable. Derive actual
commands from current workflows and fixture guides. Tests must observe behavior,
not merely mirror the chosen implementation. Keep host and device claims distinct.

Implement the agreed scope when requested, including affected callers and existing
documentation. Report the chosen behavior, tradeoff, checks, and unresolved evidence.
Do not turn ordinary implementation choices into repeated user approval gates.

Adapted principles and upstream license: [attribution](../ATTRIBUTION.md).
