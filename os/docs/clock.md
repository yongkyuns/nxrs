# System wall-clock control

`nxrs-os` supplies the wall-clock controls that Rust `std` does not expose.
Use the `os::clock` module. Continue to read wall time with
`std::time::SystemTime`, measure elapsed time with `std::time::Instant`, and
wait through ordinary std facilities.

Acquire one `os::clock::Control` through `os::clock::open()`. The handle is exclusive
among users of this library in one linked Rust image. Native clock writers, other
processes and hardware RTC setters require coordination by the same owner.
Dropping the handle releases admission and leaves an ongoing correction running;
cancellation is explicit. The provider allocates no worker, queue or heap state.

## Operations and failures

| Operation | Contract |
| --- | --- |
| `set` | Step to a `SystemTime`, including representable pre-epoch values. Success clears a correction managed by this capability. |
| `replace_adjustment` | Replace the remaining correction with signed whole microseconds and return the previous residual. Applied progress is preserved. |
| `pending_adjustment` | Query without replacing the correction. Fractional microseconds round away from zero, so zero means completed. |
| `cancel_adjustment` | Cancel the residual after accounting for applied progress and return the cancelled amount. |
| `capabilities` | Report the available software slew rate. This is a correction limit, not oscillator accuracy or a retention guarantee. |

A positive correction speeds up wall time; a negative correction slows it
without reversing it. Supported operations preserve monotonic time. Invalid
correction requests are rejected before mutation. `Unsupported`, `Busy` and
`OutOfRange` distinguish unavailable operations, an existing owner and
unrepresentable values. `Io` can follow a native operation that already took
effect and does not guarantee rollback. The [Rust contract](../src/clock.rs) defines
the API.

The private Rust libc port provides `clock_settime` and `adjtime` directly on NuttX. Its `timeval` uses the native `long` microsecond field on both 32-bit and LP64 targets, which also corrects the layout used by Rust std socket timeouts. The NuttX frontend gives normal target dependencies the same verified libc source used by Rust std. The target ABI check validates the exact layouts and constants. Build-time configuration admits clock control only when the monotonic clock is independent of wall time and enables adjustment only when supported. The Rust owner validates and serializes changes to wall time.

## NuttX binding

A consuming NuttX profile selects the capability with this profile excerpt:

```toml
[hal]
time = "nuttx"
```

Use the normal `cargo nxrs build` frontend, which checks the effective configuration against native headers and the registered patch series.
No device endpoint or physical-device catalogue entry is needed for the system
clock. An unbound build returns `Unsupported`; it does not open a host clock.

The repaired software backend reports `slew_rate_ppm: Some(500)` only when
both `CONFIG_CLOCK_TIMEKEEPING` and `CONFIG_CLOCK_ADJTIME` are enabled.
Other admitted configurations support stepping and return `Unsupported` for
adjustment, query and cancellation. Software corrections must fit signed
64-bit nanoseconds: whole-microsecond inputs range from
−9,223,372,036,854,775 through +9,223,372,036,854,775.

`CONFIG_RTC_HIRES` is rejected at acquisition, including for stepping. In that
configuration NuttX obtains monotonic time from an RTC that wall-clock setting
can change. The provider therefore cannot offer its monotonic-time contract.

### ESP32-S3 periodic timer

Patch 0153 lets the repaired software clock consume the existing
`ESP32S3_SYSTIMER_CLOCK` counter. With a 1 ms scheduler tick, realtime uses
1 ms counter increments while `Instant` retains the existing finer SYSTIMER
read path. The synchronization policy's `clock_resolution` must account for
that realtime quantization.

This path assumes one continuous SYSTIMER lifetime before its 52-bit counter
wraps, approximately 8.9 years. Counter reset, rollover, RTC retention and
sleep restoration are outside that contract. The patch introduces no counter
extension state or additional lock. The
[ESP32-S3 qualification](../../tests/nuttx-std/esp32s3-time/README.md)
keeps emulator behavior, minimal-consumer cost and physical-board qualification
separate. Product profiles do not enable software synchronization automatically.

## RTC and synchronization ownership

`hal/rtc` retains direct hardware-clock access, including the device's indication
that time was set. It exchanges whole-second `SystemTime` values; that indication
alone does not establish trustworthy UTC. Its NuttX setter also changes system
time, so it must be coordinated with the wall-clock owner. A successful
`os::clock::Control::set` may cause NuttX to update hardware RTC state, but does not
confirm that retention write.

The caller decides when to correct the clock and how to establish trusted UTC.
The OS/BSP owns RTC retention and restoring clock accounting after sleep.
The [time synchronization fixture](../../tests/nuttx-std/time-sync/README.md)
uses synthetic UTC observations to exercise these controls. GNSS timestamp
correlation, NTP source integration, physical RTC retention and deep sleep
require separate qualification.
