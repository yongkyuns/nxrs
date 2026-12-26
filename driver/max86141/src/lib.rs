//! Single-channel MAX86141 optical acquisition and tagged FIFO access.
#![forbid(unsafe_code)]

use embedded_hal::spi::{Operation, SpiDevice};

const STATUS: u8 = 0x00;
const INTERRUPT_ENABLE: u8 = 0x02;
const OVERFLOW: u8 = 0x06;
const FIFO_COUNT: u8 = 0x07;
const FIFO_DATA: u8 = 0x08;
const FIFO_WATERMARK: u8 = 0x09;
const FIFO_CONFIG: u8 = 0x0a;
const SYSTEM: u8 = 0x0d;
const PPG_SYNC: u8 = 0x10;
const PPG_CONFIG_1: u8 = 0x11;
const PPG_CONFIG_2: u8 = 0x12;
const PPG_CONFIG_3: u8 = 0x13;
const PD_BIAS: u8 = 0x15;
const LED_SEQUENCE: u8 = 0x20;
const LED_CURRENT: u8 = 0x23;
const LED_RANGE: u8 = 0x2a;
const PART_ID: u8 = 0xff;
const SINGLE_LOW_POWER: u8 = 0x0c;
const SHUTDOWN: u8 = 0x02;
const RESET: u8 = 0x01;
const FIFO_FLUSH: u8 = 0x10;
const FIFO_CLEAR_STATUS: u8 = 0x08;
const SIGNAL_FAULTS: u8 = 0x2b; // ALC, LED compliance, supply range, power loss.
const FIFO_CAPACITY: u8 = 128;
const READ: u8 = 0x80;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum Led {
    One = 1,
    Two = 2,
    Three = 3,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum Rate {
    Hz25 = 0,
    Hz50 = 1,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum AdcRange {
    Ua4 = 0,
    Ua8 = 1,
    Ua16 = 2,
    Ua32 = 3,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum PhotodiodeBias {
    Pf0To65 = 1,
    Pf65To130 = 5,
    Pf130To260 = 6,
    Pf260To520 = 7,
}

/// Board-selected LED and explicit drive code (31 mA full-scale range),
/// photodiode capacitance and ADC range. The initial mode uses one exposure
/// with 117.3 µs ADC integration, internal clock and no averaging.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Config {
    pub led: Led,
    pub current_code: u8,
    pub rate: Rate,
    pub adc_range: AdcRange,
    pub photodiode_bias: PhotodiodeBias,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error<E> {
    Bus(E),
    WrongPart(u8),
    Busy,
    NotReady,
    InvalidBuffer,
    ConfigMismatch,
    SignalFault(u8),
    FifoLoss { overflow: u8, available: u8 },
    InvalidTag(u8),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Word {
    Optical(u32),
    SampleCounter(u32),
}

pub struct Batch<'a> {
    words: &'a [[u8; 3]],
    /// FIFO items still queued at the time the read was admitted.
    pub remaining: u8,
}
impl Batch<'_> {
    /// Only PPG1/first-exposure data and the device sample counter are admitted.
    pub fn words(&self) -> impl ExactSizeIterator<Item = Word> + '_ {
        self.words.iter().map(|item| {
            let value =
                (u32::from(item[0] & 7) << 16) | (u32::from(item[1]) << 8) | u32::from(item[2]);
            if item[0] >> 3 == 1 {
                Word::Optical(value)
            } else {
                Word::SampleCounter(value)
            }
        })
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum State {
    Uninitialized,
    Resetting,
    Configured,
    Running,
}

pub struct Max86141<S> {
    spi: S,
    state: State,
}

impl<S: SpiDevice<u8>> Max86141<S> {
    /// SPI mode 0, at most 4 MHz, with chip-select held across each transaction.
    pub fn new(spi: S) -> Self {
        Self {
            spi,
            state: State::Uninitialized,
        }
    }

    fn read(&mut self, register: u8) -> Result<u8, Error<S::Error>> {
        let mut value = [0];
        self.spi
            .transaction(&mut [
                Operation::Write(&[register, READ]),
                Operation::Read(&mut value),
            ])
            .map_err(Error::Bus)?;
        Ok(value[0])
    }

    fn write(&mut self, register: u8, value: u8) -> Result<(), Error<S::Error>> {
        self.spi.write(&[register, 0, value]).map_err(Error::Bus)
    }

    fn identify(&mut self) -> Result<(), Error<S::Error>> {
        let id = self.read(PART_ID)?;
        if id == 0x25 {
            Ok(())
        } else {
            Err(Error::WrongPart(id))
        }
    }

    /// Begin a device reset after verifying the exact chip. The caller waits
    /// for the bounded reset deadline before calling configure; no busy wait.
    pub fn reset(&mut self) -> Result<(), Error<S::Error>> {
        self.state = State::Uninitialized;
        self.identify()?;
        self.write(SYSTEM, RESET)?;
        self.state = State::Resetting;
        Ok(())
    }

    /// Configure the reference one-exposure mode while held in shutdown.
    pub fn configure(&mut self, config: Config) -> Result<(), Error<S::Error>> {
        if self.state != State::Resetting {
            return Err(Error::NotReady);
        }
        self.state = State::Uninitialized;
        if self.read(SYSTEM)? & RESET != 0 {
            self.state = State::Resetting;
            return Err(Error::Busy);
        }
        self.write(SYSTEM, SINGLE_LOW_POWER | SHUTDOWN)?;
        self.read(STATUS)?;
        self.read(0x01)?;
        self.write(PPG_SYNC, 0x80)?; // sample counter every eight samples
        self.write(PPG_CONFIG_1, ((config.adc_range as u8) << 2) | 3)?;
        let rate = (config.rate as u8) << 3;
        self.write(PPG_CONFIG_2, rate)?;
        self.write(PPG_CONFIG_3, 0xc0)?; // 12 us settling, no burst.
        self.write(PD_BIAS, config.photodiode_bias as u8)?;
        self.write(LED_RANGE, 0)?;
        self.write(LED_CURRENT + (config.led as u8 - 1), config.current_code)?;
        self.write(LED_SEQUENCE, config.led as u8)?;
        self.write(FIFO_WATERMARK, FIFO_CAPACITY - 4)?;
        self.write(FIFO_CONFIG, FIFO_FLUSH | FIFO_CLEAR_STATUS)?;
        self.write(INTERRUPT_ENABLE, 0xaa)?; // watermark and validity faults
        if self.read(PPG_CONFIG_2)? != rate {
            return Err(Error::ConfigMismatch);
        }
        self.state = State::Configured;
        Ok(())
    }

    pub fn start(&mut self) -> Result<(), Error<S::Error>> {
        if self.state != State::Configured {
            return Err(Error::NotReady);
        }
        self.state = State::Uninitialized;
        self.write(SYSTEM, SINGLE_LOW_POWER)?;
        if self.read(SYSTEM)? & 0x0f != SINGLE_LOW_POWER {
            return Err(Error::ConfigMismatch);
        }
        self.state = State::Running;
        Ok(())
    }

    /// Drain a snapshot into caller-owned scratch in one burst. The owner
    /// repeats immediately only when remaining words are known ready. Use a
    /// buffer compatible with its SPI controller's transfer limit.
    pub fn drain<'a>(&mut self, scratch: &'a mut [u8]) -> Result<Batch<'a>, Error<S::Error>> {
        if self.state != State::Running {
            return Err(Error::NotReady);
        }
        if scratch.len() < 3 {
            return Err(Error::InvalidBuffer);
        }
        self.state = State::Uninitialized;
        let status = self.read(STATUS)? & SIGNAL_FAULTS;
        if status != 0 {
            return Err(Error::SignalFault(status));
        }
        let available = self.read(FIFO_COUNT)?;
        // Read overflow last, immediately before the destructive FIFO read.
        // A complete pop clears this counter; a qualified acquisition owner
        // must also verify sample-counter continuity and bounded drain time.
        let overflow = self.read(OVERFLOW)? & 0x7f;
        if overflow != 0 || available >= FIFO_CAPACITY {
            return Err(Error::FifoLoss {
                overflow,
                available,
            });
        }
        let count = usize::from(available).min(scratch.len() / 3);
        let bytes = &mut scratch[..count * 3];
        if count != 0 {
            self.spi
                .transaction(&mut [Operation::Write(&[FIFO_DATA, READ]), Operation::Read(bytes)])
                .map_err(Error::Bus)?;
            for item in bytes.as_chunks::<3>().0 {
                let tag = item[0] >> 3;
                if tag != 1 && tag != 31 {
                    return Err(Error::InvalidTag(tag));
                }
            }
            let status = self.read(STATUS)? & SIGNAL_FAULTS;
            if status != 0 {
                return Err(Error::SignalFault(status));
            }
        }
        self.state = State::Running;
        Ok(Batch {
            words: bytes.as_chunks::<3>().0,
            remaining: available - count as u8,
        })
    }

    /// Stop conversion and notifications before releasing the device. A bus
    /// failure leaves the owner responsible for retrying or quarantining it.
    pub fn stop(&mut self) -> Result<(), Error<S::Error>> {
        self.state = State::Uninitialized;
        self.identify()?;
        self.write(SYSTEM, SHUTDOWN)?;
        if self.read(SYSTEM)? & SHUTDOWN == 0 {
            return Err(Error::ConfigMismatch);
        }
        self.write(INTERRUPT_ENABLE, 0)?;
        self.write(FIFO_CONFIG, FIFO_FLUSH | FIFO_CLEAR_STATUS)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use embedded_hal::spi::{ErrorKind, ErrorType};

    #[derive(Clone, Copy)]
    enum Step {
        Read(u8, u8),
        Write(u8, u8),
        Burst(&'static [u8]),
        Fault,
    }
    struct Bus<'a>(&'a [Step]);
    impl ErrorType for Bus<'_> {
        type Error = ErrorKind;
    }
    impl SpiDevice<u8> for Bus<'_> {
        fn transaction(&mut self, operations: &mut [Operation<'_, u8>]) -> Result<(), Self::Error> {
            let (&step, remaining) = self.0.split_first().expect("unexpected SPI transaction");
            self.0 = remaining;
            match (operations, step) {
                ([Operation::Write(data)], Step::Write(reg, value)) => {
                    assert_eq!(*data, &[reg, 0, value])
                }
                ([Operation::Write(command), Operation::Read(output)], Step::Read(reg, value)) => {
                    assert_eq!(*command, &[reg, 0x80]);
                    assert_eq!(output.len(), 1);
                    output[0] = value;
                }
                ([Operation::Write(command), Operation::Read(output)], Step::Burst(bytes)) => {
                    assert_eq!(*command, &[0x08, 0x80]);
                    output.copy_from_slice(bytes);
                }
                (_, Step::Fault) => return Err(ErrorKind::Other),
                _ => panic!("unexpected SPI operation"),
            }
            Ok(())
        }
    }

    const CONFIG: Config = Config {
        led: Led::Two,
        current_code: 32,
        rate: Rate::Hz50,
        adc_range: AdcRange::Ua16,
        photodiode_bias: PhotodiodeBias::Pf0To65,
    };
    // Register transactions are literal expected wire values, independent
    // of the driver's constants and encoding implementation.
    const RESET_START: [Step; 2] = [Step::Read(0xff, 0x25), Step::Write(0x0d, 1)];
    const CONFIGURE: [Step; 15] = [
        Step::Read(0x0d, 0),
        Step::Write(0x0d, 0x0e),
        Step::Read(0, 0),
        Step::Read(1, 0),
        Step::Write(0x10, 0x80),
        Step::Write(0x11, 0x0b),
        Step::Write(0x12, 8),
        Step::Write(0x13, 0xc0),
        Step::Write(0x15, 1),
        Step::Write(0x2a, 0),
        Step::Write(0x24, 32),
        Step::Write(0x20, 2),
        Step::Write(0x09, 124),
        Step::Write(0x0a, 0x18),
        Step::Write(0x02, 0xaa),
    ];
    const START: [Step; 3] = [
        Step::Read(0x12, 8),
        Step::Write(0x0d, 0x0c),
        Step::Read(0x0d, 0x0c),
    ];
    const STOP: [Step; 5] = [
        Step::Read(0xff, 0x25),
        Step::Write(0x0d, 2),
        Step::Read(0x0d, 2),
        Step::Write(2, 0),
        Step::Write(0x0a, 0x18),
    ];

    #[test]
    fn reset_configuration_and_burst_partial_drain_preserve_tagged_words() {
        use Step::*;
        let script = [
            RESET_START.as_slice(),
            &[Read(0x0d, 1)],
            CONFIGURE.as_slice(),
            START.as_slice(),
            &[
                Read(0, 0x80),
                Read(7, 3),
                Read(6, 0),
                Burst(&[0x0f, 0xff, 0xff, 0xf9, 0x23, 0x45]),
                Read(0, 0),
                Read(0, 0),
                Read(7, 1),
                Read(6, 0),
                Burst(&[0x08, 0, 1]),
                Read(0, 0),
                Read(0, 0),
                Read(7, 0),
                Read(6, 0),
            ],
            STOP.as_slice(),
        ]
        .concat();
        let mut device = Max86141::new(Bus(&script));
        assert_eq!(device.start(), Err(Error::NotReady));
        device.reset().unwrap();
        assert_eq!(device.configure(CONFIG), Err(Error::Busy));
        device.configure(CONFIG).unwrap();
        device.start().unwrap();
        let mut buffer = [0; 6];
        let batch = device.drain(&mut buffer).unwrap();
        assert_eq!(batch.remaining, 1);
        assert!(batch
            .words()
            .eq([Word::Optical(0x7ffff), Word::SampleCounter(0x12345)]));
        let batch = device.drain(&mut buffer).unwrap();
        assert_eq!(batch.remaining, 0);
        assert!(batch.words().eq([Word::Optical(1)]));
        assert_eq!(device.drain(&mut buffer).unwrap().words().len(), 0);
        device.stop().unwrap();
        assert!(matches!(device.drain(&mut buffer), Err(Error::NotReady)));
        assert!(device.spi.0.is_empty());
    }

    #[test]
    fn signal_faults_loss_and_partial_reads_invalidate_capture() {
        use Step::*;
        for (fault, expected) in [
            (&[Read(0, 0x20)][..], Error::SignalFault(0x20)),
            (
                &[Read(0, 0), Read(7, 128), Read(6, 2)],
                Error::FifoLoss {
                    overflow: 2,
                    available: 128,
                },
            ),
            (
                &[Read(0, 0), Read(7, 1), Read(6, 0), Burst(&[0xf0, 0, 0])],
                Error::InvalidTag(30),
            ),
            (
                &[Read(0, 0), Read(7, 1), Read(6, 0), Fault],
                Error::Bus(ErrorKind::Other),
            ),
            (
                &[
                    Read(0, 0),
                    Read(7, 1),
                    Read(6, 0),
                    Burst(&[8, 0, 0]),
                    Read(0, 2),
                ],
                Error::SignalFault(2),
            ),
        ] {
            let script = [
                RESET_START.as_slice(),
                CONFIGURE.as_slice(),
                START.as_slice(),
                fault,
                STOP.as_slice(),
            ]
            .concat();
            let mut device = Max86141::new(Bus(&script));
            device.reset().unwrap();
            device.configure(CONFIG).unwrap();
            device.start().unwrap();
            let mut scratch = [0; 3];
            assert!(matches!(device.drain(&mut scratch), Err(error) if error == expected));
            assert!(matches!(device.drain(&mut scratch), Err(Error::NotReady)));
            device.stop().unwrap();
            assert!(device.spi.0.is_empty());
        }
        let mut wrong = Max86141::new(Bus(&[Read(0xff, 0x24), Read(0xff, 0x24)]));
        assert_eq!(wrong.reset(), Err(Error::WrongPart(0x24)));
        assert_eq!(wrong.stop(), Err(Error::WrongPart(0x24)));
        assert!(wrong.spi.0.is_empty());
    }

    #[test]
    fn mismatched_rate_does_not_start_conversion() {
        use Step::*;
        let script = [
            RESET_START.as_slice(),
            CONFIGURE.as_slice(),
            &[Read(0x12, 16)],
            STOP.as_slice(),
        ]
        .concat();
        let mut device = Max86141::new(Bus(&script));
        device.reset().unwrap();
        assert_eq!(device.configure(CONFIG), Err(Error::ConfigMismatch));
        assert_eq!(device.start(), Err(Error::NotReady));
        device.stop().unwrap();
        assert!(device.spi.0.is_empty());
    }
}
