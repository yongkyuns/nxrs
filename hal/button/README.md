# Button input

`device::button::button().open(sink)` acquires the profile-selected momentary
button and delivers its initial level and subsequent changes to a nonblocking
sink in task context. The timestamp is monotonic observation time. The native
button device can coalesce changes during debounce or delayed reads, so this
contract reports levels, not a lossless edge count. A product owns its gesture
policy and must require a released level before arming a recording gesture.

The NuttX provider owns one open button descriptor, a cancellation pipe and one
2,560-byte worker stack reservation. It blocks on device readiness or
cancellation. The worker reports a typed fault on read or delivery failure;
its joined result retains the fault even when the notification is rejected.
The exclusive lease lasts through cancellation and callback/descriptor teardown.

## Qualification

Run `cargo test -p nxrs-button --lib` for state decoding, ownership, loss and
cancellation controls. Build the DK fixture using:

```sh
cargo nxrs build --manifest-path tests/nuttx-std/button/Cargo.toml \
  --profile nrf5340-dk-buttons
```

The fixture selects the native driver with 20 ms debounce, GPIOTE and
cancellation pipe support. `button_capture` checks initial level, LED feedback,
exclusive admission and joined reopen on a board. Native button registration
currently cannot propagate all GPIOTE allocation failures through
`BTNIOC_POLLEVENTS`. The DK fixture has no other selected GPIOTE users;
qualify IRQ admission when adding competing resources. Physical interrupt
latency, worker stack high-water and actual wake behavior require board tests.

The pinned DK cross-build linked with 148,548 B of program flash, 8,100 B
`.data` plus `.bss`, and 134 checked ABI witnesses (ARM GCC 14.3.1, December
2026). These totals include NuttX and the qualification command; stack/heap
high-water and actual device operation were not measured.
