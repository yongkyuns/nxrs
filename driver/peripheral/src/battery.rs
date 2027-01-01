/// A snapshot of the battery and its external power input.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Status {
    /// The gauge reports usable external input. A cell may also supply current.
    pub external_power: bool,
    /// Presence and reported status of the cell.
    pub battery: BatteryPresence,
}

/// Cell presence is independent of whether an available gauge has a charge estimate.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BatteryPresence {
    /// The gauge reports that no battery is fitted.
    Absent,
    /// Cell presence could not be established.
    Unknown,
    /// A cell is present with the available measurements.
    Present(Battery),
}

/// Battery measurements reported by the gauge.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Battery {
    /// The gauge's state-of-charge estimate in whole percent, from 0 to 100.
    /// `None` means the gauge could not supply an estimate.
    pub percent: Option<u8>,
    /// Reported charging or discharging state.
    pub charge_state: ChargeState,
}

/// Reported battery current-flow condition.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChargeState {
    /// The cell is charging.
    Charging,
    /// The cell is supplying current.
    Discharging,
    /// The cell is neither charging nor discharging according to the gauge.
    Standby,
    /// Current-flow condition is unknown.
    Unknown,
}

/// Synchronous battery and power-input observation contract.
pub trait Gauge {
    /// Transport- or sensor-specific read error.
    type Error;

    /// Read a battery and external-power snapshot.
    fn status(&mut self) -> Result<Status, Self::Error>;
}
