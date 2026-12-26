# One-shot temperature measurement

A watch can read a skin-contact temperature sensor without waiting on the
sensor conversion in its display or motion-acquisition tasks. The selected
MAX30208 I²C device owns one conversion at a time. It supplies a deadline to
the existing application owner, which schedules its own measurement cadence.
The HAL keeps the descriptor and physical lease until retirement.

```rust
use temperature::{Device, Progress, Session};
let mut sensor = device::temperature().open()?;
match sensor.sample()? {
    Progress::Pending(deadline) => { /* Add deadline to owner's wait. */ }
    Progress::Sample(sample) => { /* Use Celsius and capture time. */ }
}
```

Sampling before the deadline returns the same deadline without I²C access.
The driver uses a 30 ms bound (the datasheet's typical conversion is 15 ms).
The HAL starts the bound **after** the command transfer, performs one FIFO
read at expiry, and reports timeout or loss explicitly. An initialization
that finds an existing conversion in progress gets one bounded opportunity
to become ready. No polling loop, extra worker, raw-data queue or per-sample
allocation is needed. At 400 kHz, the steady-state I²C protocol uses at least
117 wire clocks (293 µs), spread across conversion start and result reads.
Controller, bus contention and actual conversion time require target
measurement; no lock is held during the conversion wait.

The sample contains signed degrees Celsius and an estimated individual
timestamp on the shared monotonic device clock, centered within the observed
conversion interval. The reported uncertainty bounds that observation window.
Sensor thermal response, skin-contact geometry and physical measurement
accuracy require separate validation. A temperature reading is a local sensor
measurement for experimental wellness processing.

If a conversion is outstanding, `Session::close()` returns its remaining
retirement deadline. At that deadline it disables IRQ and flushes the FIFO
through the selected driver. Unknown completion or a failed retirement
quarantines the physical instance. A subsequent open is admitted only after
successful close. Absence is `Unsupported`; a failed conversion retains its
first typed error rather than reporting a stale measurement as new.

## Qualification

Host tests exercise conversion timing, no early bus access, timeout, startup
recovery, exclusive lease, uncertain write and joined retirement. The native
fixture selects the real driver, I²C provider and profile on NuttX SIM. The
register model marks one signed conversion ready after 15 ms and checks the
reported timestamp window against an independent device-clock observation.

```sh
cargo nxrs build --manifest-path tests/nuttx-std/temperature/Cargo.toml \
  --profile nuttx-sim-temperature --bin temperature-conversion \
  --command temperature_conversion \
  --target-c-source tests/nuttx-std/temperature/sim_init.c \
  --out target/nuttx-sim-temperature
python3 tests/nuttx-std/temperature/sim.py target/nuttx-sim-temperature/nuttx/nuttx
```

The AArch64 Mac NuttX SIM runner passed twice without reboot, returning
+36.25 and −0.50 °C with independent conversion-time checks (15,883–16,001 µs
reported uncertainty), no early I²C access, sticky timeout and joined
retirement/reopen. All 134 native ABI and math checks passed. The physical
clock, thermal response, I²C contention and conversion duration remain target
qualification.
