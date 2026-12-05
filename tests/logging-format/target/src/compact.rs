//! One encoder guarded for task-context producers. The fixture emits from one task.
use std::sync::{Mutex, MutexGuard};

#[path = "../../defmt-host/workload.rs"]
mod workload;

extern "C" {
    fn study_raw(bytes: *const u8, len: usize);
}

#[defmt::global_logger]
struct Logger;

struct Frame {
    encoder: defmt::Encoder,
    bytes: [u8; 256],
    len: usize,
    overflow: bool,
    dropped: u32,
}

static ENCODER: Mutex<Frame> = Mutex::new(Frame {
    encoder: defmt::Encoder::new(),
    bytes: [0; 256],
    len: 0,
    overflow: false,
    dropped: 0,
});
static mut ACTIVE: Option<MutexGuard<'static, Frame>> = None;

fn append(buffer: &mut [u8; 256], len: &mut usize, overflow: &mut bool, data: &[u8]) {
    if *overflow || data.len() > buffer.len() - *len {
        *overflow = true;
    } else {
        buffer[*len..*len + data.len()].copy_from_slice(data);
        *len += data.len();
    }
}

impl Frame {
    fn begin(&mut self) {
        self.len = 0;
        self.overflow = false;
        let Self {
            encoder,
            bytes,
            len,
            overflow,
            ..
        } = self;
        encoder.start_frame(|data| append(bytes, len, overflow, data));
    }

    fn write(&mut self, data: &[u8]) {
        let Self {
            encoder,
            bytes,
            len,
            overflow,
            ..
        } = self;
        encoder.write(data, |data| append(bytes, len, overflow, data));
    }

    fn end(&mut self) {
        let Self {
            encoder,
            bytes,
            len,
            overflow,
            ..
        } = self;
        encoder.end_frame(|data| append(bytes, len, overflow, data));
        if self.overflow {
            self.dropped += 1;
        } else {
            // One completed frame per native write. The underlying OS ring
            // still overwrites bytes, so this does not promise frame retention.
            unsafe { study_raw(self.bytes.as_ptr(), self.len) }
        }
    }
}

// defmt calls acquire/write/release synchronously on the same task. ENCODER's
// guard protects ACTIVE for the whole frame. This fixture does not log from
// interrupts or recursively through the sink; it is not a production backend.
unsafe impl defmt::Logger for Logger {
    fn acquire() {
        let guard = ENCODER.lock().unwrap();
        unsafe {
            ACTIVE = Some(guard);
            ACTIVE.as_mut().unwrap().begin();
        }
    }

    unsafe fn write(bytes: &[u8]) {
        ACTIVE.as_mut().unwrap().write(bytes);
    }

    unsafe fn release() {
        let mut guard = ACTIVE.take().unwrap();
        guard.end();
    }

    unsafe fn flush() {}
}

pub fn emit() {
    #[cfg(feature = "rich")]
    workload::rich();
    #[cfg(not(feature = "rich"))]
    workload::scalar();
    if ENCODER.lock().unwrap().dropped != 0 {
        std::process::exit(6);
    }
}
