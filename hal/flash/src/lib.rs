//! Read, program, and erase a dedicated raw NOR flash partition.
//!
//! Use [`open`] to acquire the configured partition and [`Partition::geometry`]
//! to determine its capacity and alignment. Use `std::fs` for files.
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
