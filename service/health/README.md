# Wearable health processing

How can a watch use the same acceleration and optical measurements for its
display and recorded history? `health_service::Health` processes timestamped
samples from the caller, reports unavailable estimates explicitly and retains
the latest observations. It is an experimental wellness processor with no
physical sensor or clinical validation.

## Live sources

The optional `sources` feature connects the existing health processing to
caller-selected IMU, PPG and temperature HAL devices. `sources::start` owns
the motion-to-pulse freshness checks and the sensor sessions. Supply one
bounded task-context wake callback. `Sources::reading` returns fresh steps,
pulse in BPM, skin temperature in degrees Celsius and the next deadline for
the caller’s existing wait point. The activity estimator requires 25–50 Hz;
temperature uses one-second requests with two-second freshness.
`Sources::retire` returns the next retirement deadline until the HAL owners
are quiescent, then returns retained device faults. `Sources::faults` exposes
initialization, acquisition and retirement faults without treating an optional
unbound sensor as failed. Readings become unavailable once retirement starts.

The service creates no acquisition worker or raw-sample queue. It processes
ordered observations on the HAL owners and publishes through the existing
latest-value channels. The temperature HAL owns actual conversion readiness.
The [smartwatch](../../app/smartwatch/README.md) supplies the devices and maps
the readings to its screen and history format.

## Caller-owned samples and replay

Reuse the existing BMI270/IMU acquisition and FIFO path. Supply `Health::imu`
with the normalized `imu::ImuSample` when capture time is available, and call
`Health::pulse` for one selected green optical channel. The [PPG HAL](../../hal/ppg/README.md) delivers ordered normalized optical
intensity with capture-time uncertainty and terminal signal or FIFO faults.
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
`skin_temperature` and immediately replaces its previous estimate. This
synchronous API creates no worker, queue or timer.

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
cargo test --locked -p nxrs-health-service --features sources
```

The generated replay checks 19 labeled candidate steps at 25 and 50 Hz,
rejects extra peaks within the minimum interval, and uses known 60/120 BPM
optical periods at reference rates and 32/64 Hz. It also checks motion,
discontinuities, source retirement/restart, invalid/flat optical data and
staleness. The Mac host measured 248 B for `Health` and zero Rust global
allocator calls through the replay's complete lifetime. This is not a
measurement of Nordic execution, stack or sensor accuracy.

For independent optical accuracy testing, use
[PPG-DaLiA](https://doi.org/10.24432/C53890) (Reiss, Indlekofer and Schmidt,
2019, CC BY 4.0). It contains wrist acceleration at 32 Hz, BVP at 64 Hz and
chest ECG reference measurements. It is a processed wrist signal with
different optics from the proposed MAX86141. The replay feeds the original
synchronized samples into `Health` in time order and compares each available
estimate at the end of the dataset's 8-second ECG window (2-second shift).
Mixed-activity windows are grouped with transitions. Coverage counts windows
with an available estimate; mean absolute error (MAE) covers those windows only.

With Python 3.11 or newer and NumPy installed, extract the official dataset's
outer archive and use the inner `data.zip` or an extracted subject `.pkl`:

```sh
python service/health/tests/ppg_dalia.py data.zip --subject S10 --out /tmp/S10.csv
NXRS_PPG_REPLAY=/tmp/S10.csv cargo test --locked -p nxrs-health-service --test ppg_dalia -- --ignored --nocapture
```

Mac replay of S10 (subject SHA-256 `bed48c8e38bdaed8fbd5e3f662b49d240119a98dfe4619e4902931a0335f4e4f`)
processed 681,472 optical samples and 340,736 acceleration samples. Of 5,321
ECG windows, 1,114 had an estimate (20.94% coverage, 1.24 bpm MAE). Sitting
coverage was 79.39% (0.94 bpm MAE), working 46.22% (1.21 bpm MAE), and walking
3.35% (2.59 bpm MAE). Stairs and cycling had no available estimates. The
motion gate deliberately suppresses uncertain estimates, so low error on the
accepted subset does not establish accuracy during general activity. This
single-subject result is an initial dataset check. Full population replay,
physical IMU mode, optical sensing and MAX30208 temperature driver qualification
remain open under [#680](https://github.com/yongkyuns/nxrs/issues/680).
