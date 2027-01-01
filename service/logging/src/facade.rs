use log::{Level, LevelFilter, Log, Metadata, Record, SetLoggerError};
use std::fmt::{self, Write};
use std::io::{self, Write as IoWrite};
use std::sync::atomic::{AtomicU8, Ordering};

/// One bounded UTF-8 line. Control characters that would split a line or
/// terminate a C string become spaces.
pub struct Line {
    bytes: [u8; 256],
    len: usize,
}

impl Line {
    fn from_record(record: &Record<'_>) -> Self {
        let mut line = Self {
            bytes: [0; 256],
            len: 0,
        };
        let _ = write!(
            line,
            "[{} {}] {}",
            record.level(),
            record.target(),
            record.args()
        );
        line.bytes[line.len] = b'\n';
        line.len += 1;
        line
    }

    /// Borrow the complete UTF-8 log line as bytes.
    pub fn as_bytes(&self) -> &[u8] {
        &self.bytes[..self.len]
    }
}

impl Write for Line {
    fn write_str(&mut self, text: &str) -> fmt::Result {
        let available = (self.bytes.len() - 1).saturating_sub(self.len);
        let mut len = text.len().min(available);
        while !text.is_char_boundary(len) {
            len -= 1;
        }
        let source = &text.as_bytes()[..len];
        let destination = &mut self.bytes[self.len..self.len + len];
        // ASCII controls cannot occur inside a multi-byte UTF-8 character.
        // Copy bytes directly and sanitize only the three line-breaking bytes.
        for (destination, &byte) in destination.iter_mut().zip(source) {
            *destination = match byte {
                b'\n' | b'\r' | b'\0' => b' ',
                _ => byte,
            };
        }
        self.len += len;
        if len == text.len() {
            Ok(())
        } else {
            Err(fmt::Error)
        }
    }
}

struct Backend<F> {
    level: LevelFilter,
    emit: F,
}

impl<F: Fn(Level, Line) + Send + Sync> Log for Backend<F> {
    fn enabled(&self, metadata: &Metadata<'_>) -> bool {
        metadata.level() <= self.level
    }

    fn log(&self, record: &Record<'_>) {
        if self.enabled(record.metadata()) {
            (self.emit)(record.level(), Line::from_record(record));
        }
    }

    fn flush(&self) {}
}

/// Install one backend at startup. Its callback runs on the logging caller.
pub fn install(
    level: LevelFilter,
    emit: impl Fn(Level, Line) + Send + Sync + 'static,
) -> Result<(), SetLoggerError> {
    log::set_boxed_logger(Box::new(Backend { level, emit }))?;
    log::set_max_level(level);
    Ok(())
}

const INSTALLING: u8 = 1;
const INSTALLED: u8 = 2;
static STATE: AtomicU8 = AtomicU8::new(0);
struct SystemLogger {
    native: bool,
}

impl Log for SystemLogger {
    fn enabled(&self, metadata: &Metadata<'_>) -> bool {
        metadata.level() <= log::max_level()
    }

    fn log(&self, record: &Record<'_>) {
        if !self.enabled(record.metadata()) {
            return;
        }
        let line = Line::from_record(record);
        if self.native {
            use syslog::Priority;
            let priority = match record.level() {
                Level::Error => Priority::Error,
                Level::Warn => Priority::Warning,
                Level::Info => Priority::Info,
                Level::Debug | Level::Trace => Priority::Debug,
            };
            let _ = syslog::write(priority, line.as_bytes());
        } else {
            let _ = io::stderr().lock().write_all(line.as_bytes());
        }
    }

    fn flush(&self) {}
}

static NATIVE: SystemLogger = SystemLogger { native: true };
static STDERR: SystemLogger = SystemLogger { native: false };

/// Install the ordinary system logger once. Repeated calls may update its
/// level; an overlapping installation returns immediately. The process-wide
/// logger owns no task or descriptor and needs no retirement on app restart.
pub fn init(level: LevelFilter) -> io::Result<()> {
    if let Err(state) = STATE.compare_exchange(0, INSTALLING, Ordering::AcqRel, Ordering::Acquire) {
        return if state == INSTALLED {
            log::set_max_level(level);
            Ok(())
        } else {
            Err(io::ErrorKind::WouldBlock.into())
        };
    }
    let result = match syslog::prepare() {
        Ok(()) => log::set_logger(&NATIVE).map_err(|_| {
            let _ = syslog::write(
                syslog::Priority::Error,
                b"syslog: logger already installed\n",
            );
            io::ErrorKind::AlreadyExists.into()
        }),
        Err(error) if error.kind() == io::ErrorKind::Unsupported => {
            // Preserve an embedding caller's logger when system logging is unbound.
            if log::set_logger(&STDERR).is_err() {
                STATE.store(0, Ordering::Release);
                return Ok(());
            }
            Ok(())
        }
        Err(error) => Err(error),
    };
    if result.is_ok() {
        log::set_max_level(level);
        STATE.store(INSTALLED, Ordering::Release);
    } else {
        STATE.store(0, Ordering::Release);
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formatter_copies_utf8_and_preserves_the_completed_prefix_on_overflow() {
        let mut line = Line {
            bytes: [0; 256],
            len: 0,
        };
        line.write_str("a\r\n\0é").unwrap();
        assert_eq!(line.as_bytes(), "a   é".as_bytes());
        line.write_str(std::str::from_utf8(&[b'x'; 248]).unwrap())
            .unwrap();
        assert_eq!(line.len, 254);
        assert!(line.write_str("é").is_err());
        assert_eq!(line.len, 254);
        line.write_str("!").unwrap();
        assert_eq!(line.len, 255);
        assert!(line.write_str("x").is_err());
        assert_eq!(line.as_bytes().last(), Some(&b'!'));
        assert!(line.write_str("").is_ok());

        let body = std::str::from_utf8(&[b'x'; 256]).unwrap();
        let mut completed =
            Line::from_record(&Record::builder().args(format_args!("{body}")).build());
        assert_eq!(completed.as_bytes().len(), 256);
        assert!(completed.write_str("x").is_err());
        assert_eq!(completed.as_bytes().last(), Some(&b'\n'));
        assert!(completed.write_str("").is_ok());
    }

    #[test]
    fn formatter_bounds_utf8_and_retains_the_line_ending() {
        let line = Line::from_record(
            &Record::builder()
                .level(log::Level::Warn)
                .target("service")
                .args(format_args!("first\n\0{}", "é".repeat(256)))
                .build(),
        );
        let text = std::str::from_utf8(line.as_bytes()).unwrap();
        assert!(text.len() <= 256);
        assert!(text.starts_with("[WARN service] first  é"));
        assert!(text.ends_with('\n'));
        assert_eq!(text.lines().count(), 1);
    }
}
