# Ordered optical measurements

A wearable needs individual light-intensity measurements on the same device
clock as its motion samples. The `ppg` HAL owns one selected optical device's
acquisition lifetime. The MAX86141 driver handles its register protocol and
FIFO. The profile selects the SPI resource, one optical exposure, and either a
falling-edge FIFO interrupt or a periodic wake when that pin is unavailable.

```rust
use ppg::{Device, Event, Session};

let (mut capture, applied) = device::ppg().open(|event| {
    // Deliver directly to the bounded consumer in acquisition task context.
    // Return its typed rejection if this ordered sample cannot be accepted.
    consume(event)
})?;
// ...
capture.request_stop()?;
capture.join()?;
```

Each sample has a session-relative sequence, normalized ADC intensity, nominal
sample interval, monotonic device-clock timestamp, timestamp source and timing
uncertainty. The MAX86141's nominal 25 and 50 Hz hardware-divider intervals are
40,009 and 19,989 µs, respectively. Its sample-counter tag occurs every eight
optical samples. The raw 19-bit counter is opaque; the datasheet does not define
an exact elapsed-time unit. The driver validates the tag cadence and overflow
status. The HAL estimates times from the timestamped watermark or FIFO-count
observation, preserving strictly increasing timestamps and reporting the
observation uncertainty. Optical conversion delay and oscillator tolerance
require independent physical measurement. A periodic wake is only a reason
to inspect FIFO readiness. A configured interrupt must work before acquisition
can proceed.

The HAL holds one physical lease, one shared acquisition worker (16 KiB stack
reservation), and 512 bytes of reusable optical samples. Each SPI burst uses
at most 252 bytes of raw word scratch and two command bytes. No added queue,
per-sample allocation or retry when data is absent. At 2 MHz a five-word
watermark transaction path needs about 116 µs of SPI wire time, or roughly
0.15% at one drain per 80 ms. Hardware FIFO capacity is 128 words. Delayed
drains must pass the conservative headroom and continuity checks. On overflow,
unknown timing, bad data, timeout or rejected delivery, acquisition stops and
retains the first undelivered sequence and fault through join. Cancellation
wakes the poll and retires the sensor and interrupt before releasing the lease;
uncertain retirement quarantines the device. An unbound sensor reports
`Unsupported`. A configured chip with an unexpected identity reports
`InvalidData`, and a configured interrupt that cannot register reports `Io`.

## Qualification

Host driver and clock tests check partial batches, counter rollover/cadence,
known elapsed time, loss, cancellation and admission rejection. The native
fixture runs the actual Rust driver, generated instance and NuttX SPI/GPIO
providers against a register-model lower half. Both wake modes use the same
firmware command and sensor model.

```sh
cargo nxrs build --manifest-path tests/nuttx-std/ppg/Cargo.toml \
  --profile nuttx-sim-ppg --bin ppg-capture --command ppg_capture \
  --target-c-source tests/nuttx-std/ppg/sim_init.c --out target/nuttx-sim-ppg
python3 tests/nuttx-std/ppg/run_sim.py target/nuttx-sim-ppg/nuttx/nuttx
```

For the periodic variant, add `--overlay tests/profiles/nuttx-sim-ppg-periodic.overlay.toml`
to the build and `--periodic` to the runner. The independent injected sample
time and ADC values are compared with every received sample. The fixture also
checks duplicate-open rejection, joined restart, overflow and cancellation.
The AArch64 Mac NuttX SIM delivered 36 ordered samples per IRQ run and 38
per periodic run from 40 model conversions before stopping (two runs each).
Both measured 3,876 bytes of worker stack
high-water (SIM's host-adjusted reservation is larger than the requested
16 KiB). The generated named constructor also links in the ordinary Nordic
watch and has passed the [combined watch native SIM](../../app/smartwatch/README.md)
with the actual BMI270 and MAX86141 driver paths, a 60 BPM pixel oracle and
motion invalidation. Nordic interrupt latency, sensor electrical/optical
performance, physical sample-time error and matched product stack/CPU load
remain to be measured. The output supports experimental wellness processing
only.
