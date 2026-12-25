# Wearable health processing

How can a watch use the same acceleration and optical measurements for its
display and recorded history? `health_service::Health` processes timestamped
samples from the caller, reports unavailable estimates explicitly and retains
the latest observations. It is an experimental wellness processor with no
physical sensor or clinical validation.

## Caller contract

Reuse the existing BMI270/IMU acquisition and FIFO path. Supply `Health::imu`
with the normalized `imu::ImuSample` when capture time is available, and call
`Health::pulse` for one selected green optical channel. The [MAX86141 chip driver](../../driver/max86141/README.md) provides raw tagged
FIFO data. The future acquisition HAL owns channel identity, ADC validity, FIFO loss and hardware timing;
`PulseInput` describes the selected algorithm input. Do not feed interleaved
channels to this processor or convert a missing optical sample to zero. Both
sources use the shared monotonic microsecond clock. Deliver acceleration up to
each optical sample's capture time so motion information is causal.

```rust
use health_service::{Activity, Health, Observation, PulseInput, Snapshot};

fn acceleration(health: &mut Health, sample: imu::ImuSample) -> Observation<Activity> {
    health.imu(sample)
}

fn optical(health: &mut Health, sample: PulseInput) -> Observation<u16> {
    health.pulse(sample)
}

fn display(health: &Health, now_us: u64) -> Snapshot {
    health.latest(now_us)
}
```

Send returned observations through the caller's existing bounded ordered
delivery for recording, together with the source samples when raw history is
required. Publish the latest snapshot through the existing latest-state delivery
for the UI. An absent snapshot field has never been observed. An unavailable
observation has its own source time and a typed reason. Call `imu_stopped` or
`pulse_stopped` after the respective acquisition retires, and only then start
a new source sequence. A missing temperature measurement is `None` in
`skin_temperature` and immediately replaces its previous estimate. No module
creates a worker, queue or timer here.

The smartwatch's optional `steps` and `heart_rate_bpm` fields can consume
these observations without knowing the sensor implementation. A UI that shows
an unqualified total step count should leave `steps` absent after a detected
gap until a new counting period begins.

```rust
let snapshot = health.latest(now_us);
let steps = snapshot.activity
    .and_then(|reading| reading.value.ok())
    .filter(|activity| activity.gaps == 0)
    .map(|activity| activity.observed_steps);
let heart_rate_bpm = snapshot.pulse_bpm.and_then(|reading| reading.value.ok());
```

## Algorithms and initial operating bounds

- Acceleration at 25–50 Hz uses squared magnitude thresholds around gravity,
  hysteresis and a 300 ms minimum interval between candidate steps. A decaying
  vector-change energy estimate detects motion without depending on gyro data.
  The cumulative count describes detected steps; sequence or timestamp gaps
  invalidate the segment and increment its discontinuity count.
- Optical samples at 25–64 Hz use an adaptive baseline and envelope to locate
  positive pulse peaks. Three successive intervals in the 300–1,500 ms range
  must agree within 20% of their mean. Motion, unknown motion, invalid samples,
  missing samples or irregular peaks suppress the estimate. This baseline
  detector provides no validated pulse accuracy or oxygen saturation estimate.
- Skin-contact temperature is passed through with its observation time. PCB,
  ambient conditions and mounting affect the reading; there is no estimate of
  core temperature or sensor calibration in this processor.

Timing discontinuities reject repeated/reversed sequence or timestamps,
nominal-rate changes and intervals outside 50–150% of the assigned sample
period. The latest activity and pulse observations expire after 200 ms.
Temperature expires after 15 s for the planned 0.1–1 Hz measurements. All
processing uses bounded scalar state and a three-interval array. Per-sample
work is constant, with no square root, FFT or heap-backed window. These are
implementation bounds, pending target cycle and stack measurement.

## Repeatable host qualification

```sh
cargo test --locked -p nxrs-health-service
```

The generated replay checks 19 labeled candidate steps at 25 and 50 Hz,
rejects extra peaks within the minimum interval, and uses known 60/120 BPM
optical periods at reference rates and 32/64 Hz. It also checks motion,
discontinuities, source retirement/restart, invalid/flat optical data and
staleness. The Mac host measured 248 B for `Health` and zero Rust global
allocator calls through the replay's complete lifetime. This is not a
measurement of Nordic execution, stack or sensor accuracy.

For independent optical accuracy testing, the planned replay source is
[PPG-DaLiA](https://doi.org/10.24432/C53890) (Reiss, Indlekofer and Schmidt,
2019, CC BY 4.0). It contains wrist acceleration at 32 Hz, BVP at 64 Hz and
chest ECG reference measurements. It is a processed wrist signal with
different optics from the proposed MAX86141. The generated tests exercise its
cadences. Real dataset extraction and error/coverage by activity condition
remain pending, as do physical IMU mode, optical sensor and MAX30208
temperature driver qualification under [#680](https://github.com/yongkyuns/nxrs/issues/680).
