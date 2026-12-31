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
- The Linux, macOS and Windows providers and the explicit host mock share
  one Rust dispatcher per process. It starts on first registration with a
  64 KiB requested worker stack, blocks on a condition variable until the
  next deadline or registration change, and exits when the last timer is
  released. Each registration owns a callback allocation and a registry
  entry. Finding the next deadline scans the active registry. Callbacks run
  serially outside the registry lock, with no dispatcher allocation per
  expiration. Keep them bounded and register and cancel timers from owner
  tasks. Registration from the dispatcher callback returns `WouldBlock`.
  An unwinding callback stops that timer and reports failure on cancellation
  while other timers continue. Callback captures and panic payloads are
  destroyed on the owner task, with ordinary Rust destructor semantics.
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
publication of native notification pairs. Host tests exercise shared worker
lifetime, concurrent registration and retirement, joined cancellation,
one-shot and periodic delivery, callback panic isolation, callback-context
registration rejection and invalid periods. Physical latency and stack high-water
require board qualification.
