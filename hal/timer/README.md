# Timer HAL

Use `timer::after` for a one-shot notification or `timer::periodic` for
repeated notifications. The caller retains the returned timer and calls
`cancel()` to disarm it and join outstanding callback execution. The timer
is owned by its starting task. Dropping it also cancels.

Callbacks run in task context and should be short and nonblocking. For
example, a callback can use a typed messaging sender's `try_send` and apply
the application's overload policy. Queue admission avoids waiting for capacity
but still uses the queue mutex. The HAL has no messaging dependency.
Expirations may coalesce when the callback executor is busy. The public
interval is rounded up to milliseconds; effective resolution is native.
The timer is suitable for application scheduling. Acquisition timestamps
come from the owning device HAL.

## Providers

- NuttX uses POSIX timers with `SIGEV_THREAD` and a single LPWORK kernel
  worker. The profile requires a flat build, enabled POSIX timers, and
  `SIG_EVTHREAD`, `SCHED_LPWORK`, `SCHED_LPNTHREADS=1` with
  `SIG_EVTHREAD_HPWORK` disabled. A product already running LPWORK reuses it.
  Each timer allocates its callback state and native timer at creation,
  without a dedicated Rust worker or steady-state heap allocation.
- The explicit host mock uses a cancellable std worker to exercise the
  application's callback and shutdown behavior.
- An unbound provider returns an unsupported error.

NuttX retirement first disarms the watchdog and synchronously cancels queued
work. The configured single worker is required for the callback lifetime
barrier. NuttX patch 0261 synchronizes the `SIGEV_THREAD` function and value
between the publishing context and the worker on SMP. Rust retains callback
storage through successful native deletion;
an uncertain retirement disables callback execution and retains storage.
Cancellation and destruction may wait for an executing callback, so callbacks must have bounded execution and must not cancel their own timer. The retained handle is task-local
and cannot be sent to the callback.

The Blinky tutorial exercises callback delivery and successive
start/cancel lifetimes in WROOM QEMU. With a temporary stack-coloration
overlay, five complete runs returned to the same task list. The shared
LPWORK stack reserved 2,048 bytes and reached 640 of 1,776 usable bytes.
The [SMP qualification](../../tests/nuttx-std/timer-smp/README.md) exercises
active callback cancellation across two cores, along with concurrent
publication of native notification pairs. Host tests exercise cancellation,
one-shot delivery and invalid periods. Physical latency and stack high-water
require board qualification.
