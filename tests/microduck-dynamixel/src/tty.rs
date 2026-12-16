use nxrs_dynamixel::{
    FeedbackError, FeedbackRead, JointFeedback, FEEDBACK_ADDRESS, FEEDBACK_BYTES, MAX_DEVICES,
};
use std::{
    fs::{File, OpenOptions},
    io::{self, Read, Write},
    os::{fd::AsRawFd, unix::fs::OpenOptionsExt},
    sync::atomic::{AtomicBool, Ordering},
    time::{Duration, Instant},
};

const PERIOD: Duration = Duration::from_millis(20);
const IMU_ID: u8 = 200;
const TORQUE_ENABLE: u16 = 64;
static PORT_OWNED: AtomicBool = AtomicBool::new(false);

struct Serial {
    file: File,
    deadline: Instant,
}

impl Serial {
    fn transfer(
        &self,
        writable: bool,
        mut operation: impl FnMut(&File) -> io::Result<usize>,
    ) -> io::Result<usize> {
        loop {
            remaining(self.deadline)?;
            match operation(&self.file) {
                Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => {}
                result => return result,
            }
            let timeout = remaining(self.deadline)?.as_micros().div_ceil(1000) as i32;
            match acquisition::nuttx::poll_device(self.file.as_raw_fd(), writable, timeout) {
                Ok(true) => {}
                Ok(false) => return Err(io::ErrorKind::TimedOut.into()),
                Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
                Err(error) => return Err(error),
            }
        }
    }
}

fn remaining(deadline: Instant) -> io::Result<Duration> {
    deadline
        .checked_duration_since(Instant::now())
        .filter(|duration| !duration.is_zero())
        .ok_or_else(|| io::ErrorKind::TimedOut.into())
}

impl Read for Serial {
    fn read(&mut self, bytes: &mut [u8]) -> io::Result<usize> {
        self.transfer(false, |mut file| file.read(bytes))
    }
}

impl Write for Serial {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.transfer(true, |mut file| file.write(bytes))
    }

    fn flush(&mut self) -> io::Result<()> {
        self.file.flush()
    }
}

pub(super) fn run() -> Result<(), FeedbackError> {
    let mut args = std::env::args().skip(1);
    let (Some(samples), Some(ids)) = (
        args.next().and_then(|arg| arg.parse::<u32>().ok()),
        args.next(),
    ) else {
        eprintln!("Usage: microduck_dxl <samples> <id,id,...>");
        return Err(FeedbackError::InvalidIds);
    };
    if samples == 0 || args.next().is_some() {
        return Err(FeedbackError::InvalidIds);
    }
    let ids = ids
        .split(',')
        .map(str::parse::<u8>)
        .collect::<Result<Vec<_>, _>>()
        .map_err(|_| FeedbackError::InvalidIds)?;
    let request = FeedbackRead::new(FEEDBACK_ADDRESS, &ids)?;
    if PORT_OWNED.swap(true, Ordering::AcqRel) {
        return Err(FeedbackError::Io(io::ErrorKind::ResourceBusy.into()));
    }
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .custom_flags(acquisition::nuttx::nonblocking_flag())
        .open("/dev/ttyS1");
    let file = file.map_err(|error| {
        PORT_OWNED.store(false, Ordering::Release);
        FeedbackError::Io(error)
    })?;
    let result = sample(file, &ids, request, samples);
    if result.is_ok() {
        PORT_OWNED.store(false, Ordering::Release);
    }
    result
}

fn sample(
    file: File,
    ids: &[u8],
    request: FeedbackRead<'_>,
    samples: u32,
) -> Result<(), FeedbackError> {
    // Let any reply from a previous command finish before discarding pending
    // input. NuttX keeps bytes in the software ring across close and reopen.
    std::thread::sleep(PERIOD);
    let mut pending = [0; 512];
    match (&file).read(&mut pending) {
        Ok(_) => {}
        Err(error) if error.kind() == io::ErrorKind::WouldBlock => {}
        Err(error) => return Err(FeedbackError::Io(error)),
    }
    if acquisition::nuttx::poll_device(file.as_raw_fd(), false, 0).map_err(FeedbackError::Io)? {
        return Err(FeedbackError::Io(io::ErrorKind::ResourceBusy.into()));
    }
    let mut serial = Serial {
        file,
        deadline: Instant::now() + PERIOD,
    };
    // Bus traffic can keep the servo watchdog alive. Refuse to run a series
    // of reads while any of the addressed servos already has torque enabled.
    let servos: Vec<_> = ids.iter().copied().filter(|id| *id != IMU_ID).collect();
    if !servos.is_empty() {
        let torque = FeedbackRead::new(TORQUE_ENABLE, &servos)?;
        let mut states = [[0]; MAX_DEVICES];
        torque.read(&mut serial, &mut states[..servos.len()])?;
        if let Some(index) = states[..servos.len()]
            .iter()
            .position(|&value| value != [0])
        {
            eprintln!("id={} has torque enabled", servos[index]);
            return Err(FeedbackError::Io(io::ErrorKind::ResourceBusy.into()));
        }
    }
    let mut release = Instant::now();
    let mut feedback = [[0; FEEDBACK_BYTES]; MAX_DEVICES];
    let mut slowest = Duration::ZERO;
    for _ in 0..samples {
        std::thread::sleep(release.saturating_duration_since(Instant::now()));
        serial.deadline = release + PERIOD;
        let start = Instant::now();
        request.read(&mut serial, &mut feedback[..ids.len()])?;
        let finished = Instant::now();
        if finished >= serial.deadline {
            return Err(FeedbackError::Io(io::ErrorKind::TimedOut.into()));
        }
        slowest = slowest.max(finished.duration_since(start));
        release = serial.deadline;
    }
    for (&id, block) in ids.iter().zip(&feedback) {
        if id == IMU_ID {
            println!("id={id} imu_raw={block:02x?}");
        } else {
            let sample = JointFeedback::from_xl330(block);
            println!(
                "id={id} position={} velocity={}",
                sample.position, sample.velocity
            );
        }
    }
    println!("samples={samples} slowest_read_us={}", slowest.as_micros());
    Ok(())
}
