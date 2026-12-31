# SMP timer notification qualification

NuttX patch 0261 protects the shared `SIGEV_THREAD` function and value
against concurrent publication. The worker takes a coherent snapshot and
releases the IRQ-safe lock before calling the function. Work submission and
synchronous cancellation remain outside this lock.

The host regression in `tests/nuttx-std/test-patches.py` deliberately schedules
the previous worker between the two stock field assignments. The stock
callback receives the wrong value; the patched callback receives a matching
function/value pair. This is a deterministic interleaving model, not a
physical timing measurement.

Run the two-core qualification using the existing ESP32-S3 target tools:

```sh
cargo nxrs build --manifest-path tests/nuttx-std/timer-smp/Cargo.toml \
  --target wroom_timer_smp \
  --target-c-source tests/nuttx-std/timer-smp/affinity.c \
  --out target/timer-smp
```

Boot the merged image using the [WROOM QEMU procedure](../../../website/guide/blinky.md#5-build-and-run-the-firmware)
and run `timer_smp`. The fixture pins the timer owner to core 0 and the
LPWORK callback to core 1. It cancels active one-shot and periodic callbacks
over 16 lifetimes, then publishes 20,000 alternating callback/value pairs.
At least three callbacks must execute, which demonstrates overlap with
publication for a single pending work item and one worker. Each delivered
pair must match and run on core 1. Coalesced notifications are allowed.

The existing first-firmware CI runs the SMP fixture twice and verifies task
list restoration. The timer HAL retains its single LPWORK worker requirement
because NuttX synchronous cancellation guarantees are qualified for that
configuration.

In ESP32-S3 QEMU, the stock stress workload completed 60,000 publications
without an observed mismatch. The forced host interleaving exposes the race
deterministically. With patch 0261, two SMP runs completed 32 timer lifetimes
and 40,000 publications, delivering 20,788 callbacks with zero mismatched
pairs or wrong-CPU callbacks. This qualifies logical concurrency and cleanup;
physical interrupt latency remains a separate device measurement.
