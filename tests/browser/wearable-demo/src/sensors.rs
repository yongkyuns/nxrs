//! Deterministic wrist sensor inputs, independent of the health estimator.
use std::f32::consts::TAU;

pub struct WristSample {
    pub acceleration: [f32; 3],
    pub angular_rate: [f32; 3],
    pub optical: Option<f32>,
    pub temperature: Option<f32>,
}

pub fn wrist(time_us: u64, walking: bool, contact: bool, bpm: u32) -> WristSample {
    let stride = (time_us % 600_000) as f32 / 600_000.0 * TAU;
    let tremor = (time_us % 280_000) as f32 / 280_000.0 * TAU;
    let (acceleration, angular_rate) = if walking {
        (
            [
                0.8 * stride.sin(),
                0.6 * stride.cos(),
                9.81 + 2.5 * stride.sin() + 0.18 * (2.0 * stride).sin(),
            ],
            [0.3 * stride.cos(), 0.5 * stride.sin(), 0.12 * stride.cos()],
        )
    } else {
        (
            [
                0.02 * tremor.sin(),
                0.01 * tremor.cos(),
                9.81 + 0.015 * tremor.sin(),
            ],
            [0.0; 3],
        )
    };
    let beat_period = 60_000_000 / u64::from(bpm);
    let beat = (time_us % beat_period) as f32 / beat_period as f32 * TAU;
    // A DC optical level, pulsatile component, secondary harmonic, and the
    // motion artifact caused by wrist movement. Contact loss is missing input.
    let artifact = if walking { 650.0 * stride.sin() } else { 0.0 };
    let optical = contact.then(|| {
        10_000.0
            + 500.0 * beat.sin()
            + 65.0 * (2.0 * beat - 0.6).sin()
            + 8.0 * tremor.sin()
            + artifact
    });
    WristSample {
        acceleration,
        angular_rate,
        optical,
        temperature: contact.then_some(36.25),
    }
}
