//! Read-only nPM1300 power input and charger observations over I²C.
//!
//! Construct [`Npm1300`] with an existing I²C bus and address. Use
//! [`Npm1300::input_status`] and [`Npm1300::power_status`] for synchronous
//! reads of USB input and charger state. The shared gauge contract may
//! report an unknown state of charge.
#![forbid(unsafe_code)]

use embedded_hal::i2c::I2c;
use peripheral::battery::{BatteryPresence, Gauge, Status};

const VBUS_STATUS: u16 = 0x0207;
const CHARGE_STATUS: u16 = 0x0334;
const CHARGE_ERROR: u16 = 0x0336;

/// Reported charger activity decoded from the PMIC.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Charger {
    /// The charger is idle.
    Idle,
    /// The battery is being charged.
    Charging,
    /// Charging completed.
    Complete,
    /// The PMIC did not report a recognized charger state.
    Unknown,
}

/// USB input and limit observations.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct InputStatus {
    /// USB input is present.
    pub present: bool,
    /// The input current limit is active.
    pub limited: bool,
    /// The input reports an overvoltage fault.
    pub overvoltage: bool,
    /// The input reports an undervoltage fault.
    pub undervoltage: bool,
    /// USB input is suspended.
    pub suspended: bool,
}

impl InputStatus {
    /// Input is present without a reported voltage fault, even during suspend.
    pub fn good(self) -> bool {
        self.present && !self.overvoltage && !self.undervoltage
    }
}

/// Observations from the PMIC, which can change between register reads.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PowerStatus {
    /// USB input observations.
    pub input: InputStatus,
    /// Decoded charger state.
    pub charger: Charger,
    /// The charger reports that recharge is needed.
    pub recharge_needed: bool,
    /// Charging is paused by temperature control.
    pub thermal_paused: bool,
    /// The battery is supplementing the input supply.
    pub supplement_active: bool,
    /// Latched BCHGERRREASON bits, retained for diagnostics.
    pub charge_error: u8,
}

/// Read-only PMIC observation driver retaining an owned I²C bus.
pub struct Npm1300<I> {
    bus: I,
    address: u8,
}

impl<I> Npm1300<I> {
    /// Construct the driver using the board-selected address without performing I/O.
    pub fn new(bus: I, address: u8) -> Self {
        Self { bus, address }
    }
}

impl<I: I2c> Npm1300<I> {
    fn read(&mut self, register: u16) -> Result<u8, I::Error> {
        let mut value = [0];
        self.bus
            .write_read(self.address, &register.to_be_bytes(), &mut value)?;
        Ok(value[0])
    }

    /// Read the input status register and decode USB input conditions.
    pub fn input_status(&mut self) -> Result<InputStatus, I::Error> {
        let input = self.read(VBUS_STATUS)?;
        Ok(InputStatus {
            present: input & 0x01 != 0,
            limited: input & 0x02 != 0,
            overvoltage: input & 0x04 != 0,
            undervoltage: input & 0x08 != 0,
            suspended: input & 0x10 != 0,
        })
    }

    /// Read input, charger and charge-error registers; values may change between reads.
    pub fn power_status(&mut self) -> Result<PowerStatus, I::Error> {
        let input = self.input_status()?;
        let state = self.read(CHARGE_STATUS)?;
        let charge_error = self.read(CHARGE_ERROR)?;
        let charger = match state & 0x1e {
            0x00 => Charger::Idle,
            0x02 => Charger::Complete,
            0x04 | 0x08 | 0x10 => Charger::Charging,
            _ => Charger::Unknown,
        };
        Ok(PowerStatus {
            input,
            charger,
            recharge_needed: state & 0x20 != 0,
            thermal_paused: state & 0x40 != 0,
            supplement_active: state & 0x80 != 0,
            charge_error,
        })
    }
}

impl<I: I2c> Gauge for Npm1300<I> {
    type Error = I::Error;

    fn status(&mut self) -> Result<Status, Self::Error> {
        let input = self.input_status()?;
        Ok(Status {
            // USB suspend disconnects VBUS from the system supply (VSYS).
            external_power: input.good() && !input.suspended,
            // Nordic documents the battery-detection field as unavailable.
            // The charger can cycle even when the battery is disconnected.
            battery: BatteryPresence::Unknown,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use embedded_hal::i2c::{ErrorKind, ErrorType, Operation};

    struct Bus {
        registers: [Result<u8, ErrorKind>; 3],
        reads: usize,
    }

    impl ErrorType for Bus {
        type Error = ErrorKind;
    }

    impl I2c for Bus {
        fn transaction(&mut self, address: u8, ops: &mut [Operation<'_>]) -> Result<(), ErrorKind> {
            assert_eq!(address, 0x6b);
            let [Operation::Write(register), Operation::Read(output)] = ops else {
                panic!("expected register read");
            };
            assert_eq!(
                *register,
                &[[0x02, 0x07], [0x03, 0x34], [0x03, 0x36]][self.reads % 3]
            );
            let value = self.registers[self.reads % 3];
            self.reads += 1;
            output[0] = value?;
            Ok(())
        }
    }

    fn gauge(input: u8, charger: u8, fault: u8) -> Npm1300<Bus> {
        Npm1300::new(
            Bus {
                registers: [Ok(input), Ok(charger), Ok(fault)],
                reads: 0,
            },
            0x6b,
        )
    }

    #[test]
    fn input_and_charger_are_independent_of_unavailable_cell_detection() {
        for (input, charger, fault, expected, good, external_power) in [
            (0, 0, 0, Charger::Idle, false, false),
            (1, 0x04, 0, Charger::Charging, true, true),
            (3, 0x08, 0, Charger::Charging, true, true),
            (1, 0x10, 0, Charger::Charging, true, true),
            (1, 0x03, 0, Charger::Complete, true, true),
            (5, 0x02, 0, Charger::Complete, false, false),
            (9, 0x40, 0, Charger::Idle, false, false),
            (0x11, 0x80, 0, Charger::Idle, true, false),
            (1, 0x04, 0x20, Charger::Charging, true, true),
            (1, 0x0c, 0, Charger::Unknown, true, true),
            (1, 0x20, 0, Charger::Idle, true, true),
        ] {
            let mut device = gauge(input, charger, fault);
            let power = device.power_status().unwrap();
            assert_eq!(power.charger, expected);
            assert_eq!(power.input.good(), good);
            assert_eq!(power.input.present, input & 1 != 0);
            assert_eq!(power.input.limited, input & 2 != 0);
            assert_eq!(power.input.suspended, input & 16 != 0);
            assert_eq!(power.charge_error, fault);
            assert_eq!(power.recharge_needed, charger & 0x20 != 0);
            assert_eq!(power.thermal_paused, charger & 0x40 != 0);
            assert_eq!(power.supplement_active, charger & 0x80 != 0);
            assert_eq!(
                device.status().unwrap(),
                Status {
                    external_power,
                    battery: BatteryPresence::Unknown
                }
            );
            assert_eq!(device.bus.reads, 4);
        }
    }

    #[test]
    fn each_failed_register_read_rejects_snapshot_and_next_read_can_recover() {
        for index in 0..3 {
            let mut device = gauge(1, 0, 0);
            device.bus.registers[index] = Err(ErrorKind::Bus);
            assert_eq!(device.power_status(), Err(ErrorKind::Bus));
            assert_eq!(device.bus.reads, index + 1);
            // The model starts a new observation for the next request.
            device.bus.reads = 0;
            device.bus.registers[index] = Ok(0);
            assert!(device.power_status().is_ok());
        }
    }
}
