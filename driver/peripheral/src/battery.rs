/// A snapshot of the battery and its external power input.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Status {
    /// The gauge reports usable external input. A cell may also supply current.
    pub external_power: bool,
    pub battery: BatteryPresence,
}

/// Cell presence is independent of whether an available gauge has a charge estimate.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BatteryPresence {
    Absent,
    Unknown,
    Present(Battery),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Battery {
    /// The gauge's state-of-charge estimate in whole percent, from 0 to 100.
    /// `None` means the gauge could not supply an estimate.
    pub percent: Option<u8>,
    pub charge_state: ChargeState,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChargeState {
    Charging,
    Discharging,
    Standby,
    Unknown,
}

pub trait Gauge {
    type Error;

    fn status(&mut self) -> Result<Status, Self::Error>;
}
