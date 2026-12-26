//! Read-only nPM1300 power input and charger observations over I²C.
#![forbid(unsafe_code)]

use embedded_hal::i2c::I2c;
use peripheral::battery::{BatteryPresence, Gauge, Status};

const VBUS_STATUS: u16 = 0x0207;
const CHARGE_STATUS: u16 = 0x0334;
const CHARGE_ERROR: u16 = 0x0336;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Charger {
    Idle,
    Charging,
    Complete,
    Unknown,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct InputStatus {
    pub present: bool,
    pub limited: bool,
    pub overvoltage: bool,
    pub undervoltage: bool,
    pub suspended: bool,
}

impl InputStatus {
    /// Input is present without a reported voltage fault.
    pub fn good(self) -> bool {
        self.present && !self.overvoltage && !self.undervoltage
    }
}

/// Observations from the PMIC, which can change between register reads.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PowerStatus {
    pub input: InputStatus,
    pub charger: Charger,
    pub recharge_needed: bool,
    pub thermal_paused: bool,
    pub supplement_active: bool,
    /// Latched BCHGERRREASON bits, retained for diagnostics.
    pub charge_error: u8,
}

pub struct Npm1300<I> {
    bus: I,
    address: u8,
}

impl<I> Npm1300<I> {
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
            external_power: input.good(),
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
        for (input, charger, fault, expected, good) in [
            (0, 0, 0, Charger::Idle, false),
            (1, 0x04, 0, Charger::Charging, true),
            (3, 0x08, 0, Charger::Charging, true),
            (1, 0x10, 0, Charger::Charging, true),
            (1, 0x03, 0, Charger::Complete, true),
            (5, 0x02, 0, Charger::Complete, false),
            (9, 0x40, 0, Charger::Idle, false),
            (0x11, 0x80, 0, Charger::Idle, true),
            (1, 0x04, 0x20, Charger::Charging, true),
            (1, 0x0c, 0, Charger::Unknown, true),
            (1, 0x20, 0, Charger::Idle, true),
        ] {
            let mut device = gauge(input, charger, fault);
            let power = device.power_status().unwrap();
            assert_eq!(power.charger, expected);
            assert_eq!(power.input.good(), good);
            assert_eq!(power.input.limited, input & 2 != 0);
            assert_eq!(power.input.suspended, input & 16 != 0);
            assert_eq!(power.charge_error, fault);
            assert_eq!(power.recharge_needed, charger & 0x20 != 0);
            assert_eq!(power.thermal_paused, charger & 0x40 != 0);
            assert_eq!(power.supplement_active, charger & 0x80 != 0);
            assert_eq!(
                device.status().unwrap(),
                Status {
                    external_power: good,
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
