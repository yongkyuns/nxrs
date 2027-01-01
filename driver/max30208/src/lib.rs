//! MAX30208 single-conversion temperature FIFO access over I²C.
//!
//! Construct [`Max30208`] with the strap-selected I²C address, including
//! its paired even address reservation. Initialize and start conversion,
//! then use [`Max30208::try_read`] when conversion is ready. The caller
//! owns the conversion deadline and retries. Values are signed degrees
//! Celsius. Stop the device before releasing the bus.
#![forbid(unsafe_code)]

use embedded_hal::i2c::I2c;
use peripheral::temperature;

const STATUS: u8 = 0x00;
const INTERRUPT_ENABLE: u8 = 0x01;
const FIFO_OVERFLOW: u8 = 0x06;
const FIFO_DATA: u8 = 0x08;
const FIFO_CONFIG_2: u8 = 0x0a;
const TEMP_SETUP: u8 = 0x14;
const GPIO_SETUP: u8 = 0x20;
const PART_ID: u8 = 0xff;
const CONVERT: u8 = 0x01;
const TEMP_SETUP_RESERVED: u8 = 0xc0;
const FIFO_FLUSH: u8 = 1 << 4;
const FIFO_READ_CLEARS_STATUS: u8 = 1 << 3;

/// Failures of temperature-sensor setup, conversion, or FIFO access.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error<E> {
    /// The underlying bus operation failed.
    Bus(E),
    /// The part identity register does not match the supported sensor.
    WrongPart(u8),
    /// The requested startup address is invalid.
    InvalidAddress,
    /// A conversion is already pending.
    Busy,
    /// No conversion is pending for reading.
    NotPending,
    /// The sensor has not completed initialization or must be initialized again.
    NotReady,
    /// The temperature FIFO overflowed or lost continuity.
    FifoLoss,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum State {
    Uninitialized,
    Idle,
    Pending,
}

/// Temperature sensor retaining its I²C transport, address and conversion state.
pub struct Max30208<I> {
    bus: I,
    startup_address: u8,
    address: u8,
    state: State,
}

impl<I: I2c> Max30208<I> {
    /// `address` is the strap-selected startup address. Its paired even
    /// address must be reserved for the same physical sensor: enabling GPIO0
    /// interrupt output forces the low address bit to zero.
    pub fn new(bus: I, address: u8) -> Self {
        Self {
            bus,
            startup_address: address,
            address,
            state: State::Uninitialized,
        }
    }

    fn read<const N: usize>(&mut self, register: u8) -> Result<[u8; N], Error<I::Error>> {
        let mut value = [0; N];
        self.bus
            .write_read(self.address, &[register], &mut value)
            .map_err(Error::Bus)?;
        Ok(value)
    }

    fn write(&mut self, register: u8, value: u8) -> Result<(), Error<I::Error>> {
        self.bus
            .write(self.address, &[register, value])
            .map_err(Error::Bus)
    }

    fn identify(&mut self) -> Result<(), Error<I::Error>> {
        if !(0x50..=0x53).contains(&self.startup_address) {
            return Err(Error::InvalidAddress);
        }
        let alternate = if self.address == self.startup_address {
            self.startup_address & !1
        } else {
            self.startup_address
        };
        let [id] = match self.read(PART_ID) {
            Ok(id) => id,
            Err(first) if alternate != self.address => {
                // A failed mode write may still have taken effect. Probe only
                // the second address already reserved for this same sensor.
                let previous = self.address;
                self.address = alternate;
                match self.read(PART_ID) {
                    Ok(id) => id,
                    Err(_) => {
                        self.address = previous;
                        return Err(first);
                    }
                }
            }
            Err(error) => return Err(error),
        };
        if id != 0x30 {
            return Err(Error::WrongPart(id));
        }
        Ok(())
    }

    /// Configure software-triggered conversion and GPIO0 data-ready interrupt.
    /// A previous conversion may still be in progress; in that case return
    /// Busy and let the owner wait for a bounded timer (IRQ is disabled).
    pub fn initialize(&mut self) -> Result<(), Error<I::Error>> {
        self.state = State::Uninitialized;
        self.identify()?;
        // GPIO1 retains its input pulldown/address strap, while GPIO0
        // presents the temperature-ready open-drain interrupt.
        self.write(INTERRUPT_ENABLE, 0)?;
        self.write(GPIO_SETUP, 0x83)?;
        self.address &= !1;
        let [setup] = self.read(TEMP_SETUP)?;
        if setup & CONVERT != 0 {
            return Err(Error::Busy);
        }
        self.write(FIFO_CONFIG_2, FIFO_FLUSH | FIFO_READ_CLEARS_STATUS)?;
        self.read::<1>(STATUS)?;
        self.write(INTERRUPT_ENABLE, 1)?;
        self.state = State::Idle;
        Ok(())
    }

    /// Admit exactly one conversion. Uncertain I²C writes require explicit
    /// reinitialization before another conversion can be started.
    pub fn start(&mut self) -> Result<(), Error<I::Error>> {
        match self.state {
            State::Idle => {}
            State::Pending => return Err(Error::Busy),
            State::Uninitialized => return Err(Error::NotReady),
        }
        self.state = State::Uninitialized;
        self.write(TEMP_SETUP, TEMP_SETUP_RESERVED | CONVERT)?;
        self.state = State::Pending;
        Ok(())
    }

    /// Read one complete temperature word if present, expressed in °C.
    /// Call after device readiness or a bounded conversion deadline. A wake
    /// is only a hint; empty FIFO returns None without waiting or allocating.
    pub fn try_read(&mut self) -> Result<Option<f32>, Error<I::Error>> {
        match self.state {
            State::Pending => {}
            State::Idle => return Err(Error::NotPending),
            State::Uninitialized => return Err(Error::NotReady),
        }
        self.state = State::Uninitialized;
        let [overflow, count] = self.read(FIFO_OVERFLOW)?;
        if overflow & 0x1f != 0 || count > 1 {
            return Err(Error::FifoLoss);
        }
        if count == 0 {
            self.state = State::Pending;
            return Ok(None);
        }
        let raw = i16::from_be_bytes(self.read(FIFO_DATA)?);
        self.state = State::Idle;
        Ok(Some(f32::from(raw) * 0.005))
    }

    /// Disable notification and discard the old session on retirement.
    /// Wait for an in-progress conversion to finish before flushing the FIFO.
    pub fn stop(&mut self) -> Result<(), Error<I::Error>> {
        self.state = State::Uninitialized;
        self.identify()?;
        self.write(INTERRUPT_ENABLE, 0)?;
        let [setup] = self.read(TEMP_SETUP)?;
        if setup & CONVERT != 0 {
            return Err(Error::Busy);
        }
        self.write(FIFO_CONFIG_2, FIFO_FLUSH | FIFO_READ_CLEARS_STATUS)?;
        self.read::<1>(STATUS)?;
        Ok(())
    }
}

fn measurement_error<E>(error: Error<E>) -> temperature::Error {
    match error {
        Error::Bus(_) => temperature::Error::Io,
        Error::WrongPart(_) | Error::InvalidAddress => temperature::Error::InvalidData,
        Error::Busy => temperature::Error::Busy,
        Error::NotPending | Error::NotReady => temperature::Error::InvalidData,
        Error::FifoLoss => temperature::Error::Gap,
    }
}

impl<I: I2c> temperature::Temperature for Max30208<I> {
    // The datasheet specifies a typical 15 ms conversion. Admit one read
    // after a 30 ms bounded wait; missing data then fails explicitly.
    const CONVERSION_TIMEOUT_US: u32 = 30_000;

    fn initialize(&mut self) -> Result<(), temperature::Error> {
        self.initialize().map_err(measurement_error)
    }

    fn start(&mut self) -> Result<(), temperature::Error> {
        self.start().map_err(measurement_error)
    }

    fn try_read(&mut self) -> Result<Option<f32>, temperature::Error> {
        self.try_read().map_err(measurement_error)
    }

    fn stop(&mut self) -> Result<(), temperature::Error> {
        self.stop().map_err(measurement_error)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use embedded_hal::i2c::{ErrorKind, ErrorType, Operation};

    #[derive(Clone, Copy)]
    enum Transaction {
        Read(u8, &'static [u8]),
        Write(u8, u8),
        Failure(u8),
        WriteFailure(u8, u8),
        At(u8, &'static Transaction),
    }

    struct Bus<'a>(&'a [Transaction]);
    impl ErrorType for Bus<'_> {
        type Error = ErrorKind;
    }
    impl I2c for Bus<'_> {
        fn transaction(
            &mut self,
            address: u8,
            ops: &mut [Operation<'_>],
        ) -> Result<(), Self::Error> {
            let (&expected, rest) = self.0.split_first().expect("unexpected transaction");
            self.0 = rest;
            let (expected_address, expected) = match expected {
                Transaction::At(address, transaction) => (address, *transaction),
                transaction => (0x50, transaction),
            };
            assert_eq!(address, expected_address);
            match (ops, expected) {
                ([Operation::Write(bytes)], Transaction::Write(reg, value)) => {
                    assert_eq!(*bytes, &[reg, value])
                }
                (
                    [Operation::Write(reg), Operation::Read(output)],
                    Transaction::Read(expected_reg, value),
                ) => {
                    assert_eq!(*reg, &[expected_reg]);
                    output.copy_from_slice(value);
                }
                ([Operation::Write(bytes)], Transaction::WriteFailure(reg, value)) => {
                    assert_eq!(*bytes, &[reg, value]);
                    return Err(ErrorKind::Bus);
                }
                ([Operation::Write(bytes), Operation::Read(_)], Transaction::Failure(reg)) => {
                    assert_eq!(*bytes, &[reg]);
                    return Err(ErrorKind::Bus);
                }
                _ => panic!("unexpected register transaction"),
            }
            Ok(())
        }
    }

    const INITIALIZE: [Transaction; 7] = [
        Transaction::Read(0xff, &[0x30]),
        Transaction::Write(0x01, 0),
        Transaction::Write(0x20, 0x83),
        Transaction::Read(0x14, &[0xc0]),
        Transaction::Write(0x0a, 0x18),
        Transaction::Read(0, &[0]),
        Transaction::Write(0x01, 1),
    ];

    #[test]
    fn conversion_is_admitted_once_and_never_returns_old_or_partial_data() {
        use Transaction::*;
        let script = [
            INITIALIZE.as_slice(),
            &[
                Write(0x14, 0xc1),
                Read(0x06, &[0, 0]),
                Read(0x06, &[0, 1]),
                Read(0x08, &[0x1c, 0xe8]),
                Write(0x14, 0xc1),
                Read(0x06, &[0, 1]),
                Read(0x08, &[0xff, 0x38]),
                Read(0xff, &[0x30]),
                Write(0x01, 0),
                Read(0x14, &[0xc0]),
                Write(0x0a, 0x18),
                Read(0, &[0]),
            ],
        ]
        .concat();
        let mut device = Max30208::new(Bus(&script), 0x50);
        assert_eq!(device.start(), Err(Error::NotReady));
        device.initialize().unwrap();
        device.start().unwrap();
        assert_eq!(device.start(), Err(Error::Busy));
        assert_eq!(device.try_read().unwrap(), None);
        assert_eq!(device.try_read().unwrap(), Some(37.0));
        assert_eq!(device.try_read(), Err(Error::NotPending));
        device.start().unwrap();
        assert_eq!(device.try_read().unwrap(), Some(-1.0));
        device.stop().unwrap();
        assert_eq!(device.start(), Err(Error::NotReady));
        assert!(device.bus.0.is_empty());
    }

    #[test]
    fn faults_invalidate_conversion_and_reopen_requires_clean_fifo() {
        use Transaction::*;
        let script = [
            INITIALIZE.as_slice(),
            &[Write(0x14, 0xc1), Read(0x06, &[1, 32])],
            INITIALIZE.as_slice(),
            &[
                Write(0x14, 0xc1),
                Read(0x06, &[0, 1]),
                Failure(0x08),
                Read(0xff, &[0x30]),
                Write(0x01, 0),
                Read(0x14, &[0xc1]),
                Read(0xff, &[0x30]),
                Write(0x01, 0),
                Read(0x14, &[0xc0]),
                Write(0x0a, 0x18),
                Read(0, &[0]),
            ],
        ]
        .concat();
        let mut device = Max30208::new(Bus(&script), 0x50);
        device.initialize().unwrap();
        device.start().unwrap();
        assert_eq!(device.try_read(), Err(Error::FifoLoss));
        assert_eq!(device.start(), Err(Error::NotReady));
        device.initialize().unwrap();
        device.start().unwrap();
        assert_eq!(device.try_read(), Err(Error::Bus(ErrorKind::Bus)));
        assert_eq!(device.start(), Err(Error::NotReady));
        assert_eq!(device.stop(), Err(Error::Busy));
        device.stop().unwrap();
        assert!(device.bus.0.is_empty());
        let mut wrong = Max30208::new(Bus(&[Read(0xff, &[0xff]), Read(0xff, &[0xff])]), 0x50);
        assert_eq!(wrong.initialize(), Err(Error::WrongPart(0xff)));
        assert_eq!(wrong.start(), Err(Error::NotReady));
        assert_eq!(wrong.stop(), Err(Error::WrongPart(0xff)));
        assert!(wrong.bus.0.is_empty());
        let mut invalid = Max30208::new(Bus(&[]), 0x54);
        assert_eq!(invalid.initialize(), Err(Error::InvalidAddress));
        let mut configured = Max30208::new(Bus(&[Read(0xff, &[0xff])]), 0x50);
        assert_eq!(
            temperature::Temperature::initialize(&mut configured),
            Err(temperature::Error::InvalidData)
        );
        assert!(configured.bus.0.is_empty());
        assert_eq!(
            temperature::Temperature::initialize(&mut invalid),
            Err(temperature::Error::InvalidData)
        );
    }

    #[test]
    fn uncertain_conversion_write_cannot_admit_a_second_command() {
        use Transaction::*;
        let script = [
            INITIALIZE.as_slice(),
            &[WriteFailure(0x14, 0xc1)],
            &[Read(0xff, &[0x30]), Write(0x01, 0), Read(0x14, &[0xc1])],
            INITIALIZE.as_slice(),
        ]
        .concat();
        let mut device = Max30208::new(Bus(&script), 0x50);
        device.initialize().unwrap();
        assert_eq!(device.start(), Err(Error::Bus(ErrorKind::Bus)));
        assert_eq!(device.start(), Err(Error::NotReady));
        assert_eq!(device.stop(), Err(Error::Busy));
        device.initialize().unwrap();
        assert!(device.bus.0.is_empty());
    }

    #[test]
    fn interrupt_address_change_and_uncertain_write_recover_using_reserved_pair() {
        use Transaction::*;
        // The GPIO write takes effect but its bus transaction fails. The
        // next initialization probes the original then the new even address.
        let script = [
            At(0x51, &Read(0xff, &[0x30])),
            At(0x51, &Write(0x01, 0)),
            At(0x51, &WriteFailure(0x20, 0x83)),
            At(0x51, &Failure(0xff)),
        ];
        let script = [
            script.as_slice(),
            INITIALIZE.as_slice(),
            &[
                Write(0x14, 0xc1),
                Read(0x06, &[0, 1]),
                Read(0x08, &[0x1c, 0xe8]),
            ],
        ]
        .concat();
        let mut device = Max30208::new(Bus(&script), 0x51);
        assert_eq!(device.initialize(), Err(Error::Bus(ErrorKind::Bus)));
        assert_eq!(device.start(), Err(Error::NotReady));
        device.initialize().unwrap();
        device.start().unwrap();
        assert_eq!(device.try_read().unwrap(), Some(37.0));
        assert!(device.bus.0.is_empty());

        let script = [
            At(0x51, &Read(0xff, &[0x30])),
            At(0x51, &Write(0x01, 0)),
            At(0x51, &Write(0x20, 0x83)),
        ];
        let script = [script.as_slice(), &INITIALIZE[3..]].concat();
        let mut device = Max30208::new(Bus(&script), 0x51);
        device.initialize().unwrap();
        assert!(device.bus.0.is_empty());
    }
}
