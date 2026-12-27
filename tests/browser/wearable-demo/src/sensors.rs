//! Aligned 25 Hz excerpts of recorded GalaxyPPG wrist measurements.
pub const SAMPLE_COUNT: usize = 60 * 25;
const BYTES_PER_SAMPLE: usize = 5 * size_of::<f32>();
const RECORDING: &[u8; 3 * SAMPLE_COUNT * BYTES_PER_SAMPLE] =
    include_bytes!("../wrist-recording.bin");

// Discriminants match the excerpt order in prepare-wrist.py.
#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub enum Scenario {
    #[default]
    Rest,
    Walking,
    Recovery,
}

impl Scenario {
    pub fn select(value: u32) -> Option<Self> {
        match value {
            0 => Some(Self::Rest),
            1 => Some(Self::Walking),
            2 => Some(Self::Recovery),
            _ => None,
        }
    }
}

pub struct WristSample {
    pub acceleration: [f32; 3],
    pub optical: Option<f32>,
    pub temperature: Option<f32>,
}

pub fn wrist(scenario: Scenario, index: usize, contact: bool) -> WristSample {
    let offset = (scenario as usize * SAMPLE_COUNT + index) * BYTES_PER_SAMPLE;
    let bytes = &RECORDING[offset..offset + BYTES_PER_SAMPLE];
    let value = |column: usize| {
        let begin = column * size_of::<f32>();
        f32::from_le_bytes(bytes[begin..begin + 4].try_into().unwrap())
    };
    WristSample {
        acceleration: [value(0), value(1), value(2)],
        optical: contact.then(|| value(3)),
        temperature: contact.then(|| value(4)),
    }
}
