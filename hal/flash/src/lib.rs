//! Read, program, and erase a dedicated raw NOR flash partition.
//!
//! Use [`open`] to acquire the configured data partition. A boot provider can
//! acquire a separate, authorized [`Partition`] through [`construction::open_mapped`].
//! Use [`Partition::geometry`] for capacity and alignment, and `std::fs` for files.
//! Operations are synchronous and may block on the flash driver. A program
//! or erase error can leave a partially modified range. Recovery belongs to
//! the caller, which must have exclusive use of the partition.
#![deny(unsafe_code)]
#![deny(missing_docs)]

/// Errors returned by partition access.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    /// No usable configured partition.
    Unsupported,
    /// The partition already has an owner.
    Busy,
    /// The requested range lies outside the partition.
    OutOfBounds,
    /// Offset or length violates the program or erase geometry.
    Unaligned,
    /// Native I/O or cache synchronization failed.
    Io,
}

/// Partition size and alignment requirements in bytes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Geometry {
    /// Total usable capacity.
    pub capacity: u32,
    /// Native program block size.
    pub program_size: u32,
    /// Native erase sector size.
    pub erase_size: u32,
}

impl Geometry {
    /// Check a partition-relative byte range against the given operation's
    /// alignment (one for reads, the program or erase size for mutations).
    /// Return the native-length value after bounds and alignment validation.
    pub fn check_range(self, offset: u32, length: usize, unit: u32) -> Result<u32, Error> {
        let length = u32::try_from(length).map_err(|_| Error::OutOfBounds)?;
        if offset > self.capacity || length > self.capacity - offset {
            return Err(Error::OutOfBounds);
        }
        if unit == 0 || !offset.is_multiple_of(unit) || !length.is_multiple_of(unit) {
            return Err(Error::Unaligned);
        }
        Ok(length)
    }
}

/// Exclusive within Nxrs. A failed cache invalidation requires reopening.
pub trait Partition {
    /// Return capacity and required program and erase alignment.
    fn geometry(&self) -> Geometry;

    /// Read at a partition-relative byte offset. Discard the buffer on error.
    fn read(&mut self, offset: u32, output: &mut [u8]) -> Result<(), Error>;

    /// Program whole aligned blocks in previously erased space. Erase before
    /// programming a block again. On error the range may be partially written.
    fn program(&mut self, offset: u32, data: &[u8]) -> Result<(), Error>;

    /// Erase whole aligned sectors to 0xff. On error the range may be partially erased.
    fn erase(&mut self, offset: u32, length: u32) -> Result<(), Error>;
}

mod platform;
pub use platform::open;

/// Construction for an exclusive native partition-map owner.
/// The owner supplies the trusted native device path and mapped capacity.
/// Applications use [`crate::open`] for their configured data partition.
pub mod construction {
    pub use crate::platform::open_mapped;
}
