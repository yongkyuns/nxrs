/// Maximum bytes admitted by one producer call.
pub const MAX_WRITE_LEN: usize = 256;
/// Maximum bytes copied by one reader call.
pub const MAX_READ_LEN: usize = 96;

/// Standard Unix message priorities used by the logging service.
#[derive(Clone, Copy, Debug)]
pub enum Priority {
    /// Error severity.
    Error,
    /// Warning severity.
    Warning,
    /// Informational severity.
    Info,
    /// Debug severity.
    Debug,
}
