//! Single-channel MAX86141 optical acquisition and tagged FIFO access.
//!
//! Construct [`Max86141`] with a mode-0 SPI device at up to 4 MHz. Select
//! typed [`Config`] settings and drain the tagged FIFO using the chip
//! operations or shared `peripheral::ppg::Ppg` contract. The caller owns
//! IRQ readiness, deadlines, and timing estimates.
#![forbid(unsafe_code)]

use embedded_hal::spi::{Operation, SpiDevice};
use peripheral::ppg;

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
const WATERMARK_ONCE: u8 = 0x04;
const WATERMARK_WORDS: u8 = 4;
const SIGNAL_FAULTS: u8 = 0x2b; // ALC, LED compliance, supply range, power loss.
const FIFO_CAPACITY: u8 = 128;
const READ: u8 = 0x80;

/// Select the MAX86141 LED current output.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum Led {
    /// LED1 output.
    One = 1,
    /// LED2 output.
    Two = 2,
    /// LED3 output.
    Three = 3,
}
/// Supported single-exposure optical sample rates.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum Rate {
    /// Nominal 25 Hz sampling.
    Hz25 = 0,
    /// Nominal 50 Hz sampling.
    Hz50 = 1,
}
impl Rate {
    // Datasheet PPG_SR table at the nominal 32768 Hz internal clock:
    // 1311 clock cycles (24.995 Hz), 655 cycles (50.027 Hz).
    /// Return the nominal interval from the hardware divider in microseconds.
    pub const fn nominal_interval_us(self) -> u32 {
        match self {
            Self::Hz25 => 40_009,
            Self::Hz50 => 19_989,
        }
    }
}

/// Photodiode current full-scale ADC range.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum AdcRange {
    /// 4 µA full scale.
    Ua4 = 0,
    /// 8 µA full scale.
    Ua8 = 1,
    /// 16 µA full scale.
    Ua16 = 2,
    /// 32 µA full scale.
    Ua32 = 3,
}
/// Photodiode capacitance range used for receiver bias configuration.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum PhotodiodeBias {
    /// 0–65 pF.
    Pf0To65 = 1,
    /// 65–130 pF.
    Pf65To130 = 5,
    /// 130–260 pF.
    Pf130To260 = 6,
    /// 260–520 pF.
    Pf260To520 = 7,
}

/// Board-selected LED and explicit drive code (31 mA full-scale range),
/// photodiode capacitance and ADC range. The initial mode uses one exposure
/// with 117.3 µs ADC integration, internal clock and no averaging.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Config {
    /// Selected LED current output.
    pub led: Led,
    /// Raw LED drive code in the configured 31 mA full-scale range.
    pub current_code: u8,
    /// Optical exposure sampling rate.
    pub rate: Rate,
    /// Photodiode ADC full-scale range.
    pub adc_range: AdcRange,
    /// Receiver bias setting for the attached photodiode capacitance.
    pub photodiode_bias: PhotodiodeBias,
}

/// Named input from the validated device profile. Interpretation remains in
/// this driver, so the build tooling never needs a model or field order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ProfileSettings {
    /// LED output number, 1 through 3.
    pub led: u8,
    /// Raw LED drive code in the configured 31 mA full-scale range.
    pub current_code: u8,
    /// Nominal optical sampling rate in hertz, 25 or 50.
    pub sample_rate_hz: u8,
    /// ADC full-scale current in microamperes, 4, 8, 16 or 32.
    pub adc_range_ua: u8,
    /// Photodiode capacitance in picofarads.
    pub capacitance_pf: u16,
}

/// Failures of optical sensor configuration or FIFO acquisition.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error<E> {
    /// The underlying bus operation failed.
    Bus(E),
    /// The part identity register does not match the supported sensor.
    WrongPart(u8),
    /// The sensor is in an incompatible active or reset state.
    Busy,
    /// The device has not reached the required state.
    NotReady,
    /// The caller's FIFO buffer cannot hold a valid transaction.
    InvalidBuffer,
    /// The configured registers did not match their requested values.
    ConfigMismatch,
    /// The hardware reported a signal or supply fault; carries status bits.
    SignalFault(u8),
    /// FIFO continuity was lost.
    FifoLoss {
        /// Native FIFO overflow counter.
        overflow: u8,
        /// Number of available FIFO words at the observation.
        available: u8,
    },
    /// An unsupported FIFO tag was encountered.
    InvalidTag(u8),
}

/// A decoded word from the configured optical FIFO.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Word {
    /// 19-bit optical ADC value from the first exposure.
    Optical(u32),
    /// Opaque 19-bit hardware sample-counter tag.
    SampleCounter(u32),
}

/// Validated FIFO words borrowed from the caller's read buffer.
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

/// Optical sensor owning an SPI device and its acquisition configuration.
pub struct Max86141<S> {
    spi: S,
    state: State,
    interval_us: u32,
    markers: MarkerCadence,
}

impl<S: SpiDevice<u8>> Max86141<S> {
    /// SPI mode 0, at most 4 MHz, with chip-select held across each transaction.
    pub fn new(spi: S) -> Self {
        Self {
            spi,
            state: State::Uninitialized,
            interval_us: 0,
            markers: MarkerCadence::default(),
        }
    }

    /// Compile the validated optical profile into the chip's typed settings.
    pub const fn profile_settings(settings: ProfileSettings) -> Config {
        let led = match settings.led {
            1 => Led::One,
            2 => Led::Two,
            3 => Led::Three,
            _ => panic!("invalid optical LED index"),
        };
        let rate = match settings.sample_rate_hz {
            25 => Rate::Hz25,
            50 => Rate::Hz50,
            _ => panic!("invalid optical sample rate"),
        };
        let adc_range = match settings.adc_range_ua {
            4 => AdcRange::Ua4,
            8 => AdcRange::Ua8,
            16 => AdcRange::Ua16,
            32 => AdcRange::Ua32,
            _ => panic!("invalid optical ADC range"),
        };
        let photodiode_bias = match settings.capacitance_pf {
            65 => PhotodiodeBias::Pf0To65,
            130 => PhotodiodeBias::Pf65To130,
            260 => PhotodiodeBias::Pf130To260,
            520 => PhotodiodeBias::Pf260To520,
            _ => panic!("invalid photodiode capacitance range"),
        };
        Config {
            led,
            current_code: settings.current_code,
            rate,
            adc_range,
            photodiode_bias,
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
        self.write(FIFO_WATERMARK, FIFO_CAPACITY - WATERMARK_WORDS)?;
        self.write(FIFO_CONFIG, FIFO_FLUSH | FIFO_CLEAR_STATUS | WATERMARK_ONCE)?;
        self.write(INTERRUPT_ENABLE, 0xaa)?; // watermark and validity faults
        if self.read(PPG_CONFIG_2)? != rate
            || self.read(PPG_SYNC)? != 0x80
            || self.read(FIFO_WATERMARK)? != FIFO_CAPACITY - WATERMARK_WORDS
            || self.read(FIFO_CONFIG)? != FIFO_CLEAR_STATUS | WATERMARK_ONCE
        {
            return Err(Error::ConfigMismatch);
        }
        self.interval_us = config.rate.nominal_interval_us();
        self.state = State::Configured;
        Ok(())
    }

    /// Enable sampling after successful configuration.
    pub fn start(&mut self) -> Result<(), Error<S::Error>> {
        if self.state != State::Configured {
            return Err(Error::NotReady);
        }
        self.state = State::Uninitialized;
        self.write(SYSTEM, SINGLE_LOW_POWER)?;
        if self.read(SYSTEM)? & 0x0f != SINGLE_LOW_POWER {
            return Err(Error::ConfigMismatch);
        }
        self.markers = MarkerCadence::default();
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

// The datasheet gives the tag cadence, but does not specify a numeric
// time unit or exact counter advance. Accept raw rollover without using the
// marker value as either a timestamp or proof of physical continuity.
#[derive(Default)]
struct MarkerCadence {
    seen: bool,
    optical: u8,
}

impl MarkerCadence {
    fn observe(&mut self, word: Word) -> Result<(), ppg::Error> {
        match word {
            Word::Optical(_) if self.optical < 8 => {
                self.optical += 1;
                Ok(())
            }
            Word::SampleCounter(_) if !self.seen || self.optical == 8 => {
                self.seen = true;
                self.optical = 0;
                Ok(())
            }
            _ => Err(ppg::Error::Gap),
        }
    }
}

fn measurement_error<E>(error: Error<E>) -> ppg::Error {
    match error {
        Error::Bus(_) => ppg::Error::Io,
        Error::WrongPart(_) => ppg::Error::InvalidData,
        Error::Busy | Error::NotReady => ppg::Error::NotReady,
        Error::InvalidBuffer | Error::ConfigMismatch | Error::InvalidTag(_) => {
            ppg::Error::InvalidData
        }
        Error::SignalFault(_) => ppg::Error::SignalFault,
        Error::FifoLoss { .. } => ppg::Error::Gap,
    }
}

impl<S: SpiDevice<u8>> ppg::Ppg for Max86141<S> {
    type Settings = Config;
    const RESET_DELAY_US: u32 = 1_000;

    fn reset(&mut self) -> Result<(), ppg::Error> {
        self.reset().map_err(measurement_error)
    }

    fn configure(&mut self, settings: Config) -> Result<ppg::AppliedConfig, ppg::Error> {
        self.configure(settings).map_err(measurement_error)?;
        Ok(ppg::AppliedConfig {
            sample_interval_us: self.interval_us,
            delivery_interval_us: self.interval_us * u32::from(WATERMARK_WORDS),
        })
    }

    fn start(&mut self) -> Result<(), ppg::Error> {
        self.start().map_err(measurement_error)
    }

    fn read_fifo(
        &mut self,
        mut now_us: impl FnMut() -> u64,
        output: &mut [f32],
    ) -> Result<ppg::Drain, ppg::Error> {
        // 84 whole words plus the two-byte command fit the current 256-byte
        // NuttX SPI transaction. No allocation or second retained FIFO.
        let mut scratch = [0; 84 * 3];
        let limit = output.len().min(84) * 3;
        let before = now_us();
        let batch = self
            .drain(&mut scratch[..limit])
            .map_err(measurement_error)?;
        let after = now_us();
        self.state = State::Uninitialized;
        let duration = after.checked_sub(before).ok_or(ppg::Error::Timing)?;

        // Overflow clears on a completed pop. Refuse an observation whose
        // time and initial FIFO headroom cannot exclude a hidden overflow
        // under the deliberately conservative qualification bound (twice
        // nominal sample rate, up to two words per sample, two spare words).
        let available = batch.words().len() + usize::from(batch.remaining);
        let headroom = usize::from(FIFO_CAPACITY) - available;
        let limit_us = (headroom.saturating_sub(2) / 2) as u64 * u64::from(self.interval_us / 2);
        if duration >= limit_us {
            return Err(ppg::Error::Gap);
        }

        let mut count = 0;
        let mut watermark_sample = None;
        for (index, word) in batch.words().enumerate() {
            self.markers.observe(word)?;
            if let Word::Optical(value) = word {
                output[count] = value as f32 * (1.0 / 524_287.0);
                count += 1;
            }
            if index + 1 == usize::from(WATERMARK_WORDS) {
                watermark_sample = count.checked_sub(1);
            }
        }
        self.state = State::Running;
        Ok(ppg::Drain {
            samples: count,
            remaining: batch.remaining != 0,
            watermark_sample,
            observed_before_us: before,
            observed_after_us: after,
        })
    }

    fn stop(&mut self) -> Result<(), ppg::Error> {
        self.stop().map_err(measurement_error)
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
    #[test]
    fn named_profile_settings_select_the_reference_register_configuration() {
        const SELECTED: Config = Max86141::<Bus<'static>>::profile_settings(ProfileSettings {
            adc_range_ua: 16,
            capacitance_pf: 65,
            current_code: 32,
            led: 2,
            sample_rate_hz: 50,
        });
        assert_eq!(SELECTED, CONFIG);
    }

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
        Step::Write(0x0a, 0x1c),
        Step::Write(0x02, 0xaa),
    ];
    const START: [Step; 6] = [
        Step::Read(0x12, 8),
        Step::Read(0x10, 0x80),
        Step::Read(0x09, 124),
        Step::Read(0x0a, 0x0c),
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
        let mut configured = Max86141::new(Bus(&[Read(0xff, 0x24)]));
        assert_eq!(
            ppg::Ppg::reset(&mut configured),
            Err(ppg::Error::InvalidData)
        );
        assert!(configured.spi.0.is_empty());
    }

    #[test]
    fn normalized_partial_fifo_verifies_marker_cadence_across_rollover() {
        use ppg::Ppg;
        use Step::*;
        let script = [
            RESET_START.as_slice(),
            CONFIGURE.as_slice(),
            START.as_slice(),
            &[
                Read(0, 0x80),
                Read(7, 9),
                Read(6, 0),
                Burst(&[8, 0, 1, 8, 0, 2, 8, 0, 3, 8, 0, 4]),
                Read(0, 0),
                Read(0, 0),
                Read(7, 5),
                Read(6, 0),
                Burst(&[8, 0, 5, 8, 0, 6, 8, 0, 7, 8, 0, 8, 0xff, 0xff, 0xfc]),
                Read(0, 0),
                Read(0, 0x80),
                Read(7, 9),
                Read(6, 0),
                Burst(&[
                    8, 0, 9, 8, 0, 10, 8, 0, 11, 8, 0, 12, 8, 0, 13, 8, 0, 14, 8, 0, 15, 8, 0, 16,
                    0xf8, 0, 4,
                ]),
                Read(0, 0),
                // A second marker before eight optical words is a detected gap.
                Read(0, 0),
                Read(7, 1),
                Read(6, 0),
                Burst(&[0xf8, 0, 5]),
                Read(0, 0),
            ],
            STOP.as_slice(),
        ]
        .concat();
        let mut device = Max86141::new(Bus(&script));
        Ppg::reset(&mut device).unwrap();
        assert_eq!(
            Ppg::configure(&mut device, CONFIG)
                .unwrap()
                .sample_interval_us,
            19_989
        );
        Ppg::start(&mut device).unwrap();
        let mut values = [0.0; 9];
        let mut tick = 0;
        let mut clock = || {
            tick += 100;
            tick
        };
        let first = device.read_fifo(&mut clock, &mut values[..4]).unwrap();
        assert_eq!(
            (first.samples, first.remaining, first.watermark_sample),
            (4, true, Some(3))
        );
        assert_eq!(values[0], 1.0 / 524_287.0);
        let second = device.read_fifo(&mut clock, &mut values[..5]).unwrap();
        assert_eq!((second.samples, second.remaining), (4, false));
        let wrapped = device.read_fifo(&mut clock, &mut values).unwrap();
        assert_eq!(wrapped.samples, 8);
        assert_eq!(values[7], 16.0 * (1.0 / 524_287.0));
        assert_eq!(
            device.read_fifo(&mut clock, &mut values),
            Err(ppg::Error::Gap)
        );
        assert_eq!(
            device.read_fifo(&mut clock, &mut values),
            Err(ppg::Error::NotReady)
        );
        Ppg::stop(&mut device).unwrap();
        assert!(device.spi.0.is_empty());
    }

    #[test]
    fn elapsed_drain_must_not_hide_an_overflow() {
        use ppg::Ppg;
        use Step::*;
        let script = [
            RESET_START.as_slice(),
            CONFIGURE.as_slice(),
            START.as_slice(),
            &[
                Read(0, 0x80),
                Read(7, 4),
                Read(6, 0),
                Burst(&[8, 0, 1, 8, 0, 2, 8, 0, 3, 8, 0, 4]),
                Read(0, 0),
            ],
            STOP.as_slice(),
        ]
        .concat();
        let mut device = Max86141::new(Bus(&script));
        Ppg::reset(&mut device).unwrap();
        Ppg::configure(&mut device, CONFIG).unwrap();
        Ppg::start(&mut device).unwrap();
        let mut time = [0, 1_000_000].into_iter();
        assert_eq!(
            device.read_fifo(|| time.next().unwrap(), &mut [0.0; 4]),
            Err(ppg::Error::Gap)
        );
        Ppg::stop(&mut device).unwrap();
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
