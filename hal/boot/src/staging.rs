//! Bounded inactive-slot transfer. No image parser or cryptography lives here.
use crate::DeviceError;

use flash::{Geometry, Partition};

pub(crate) fn flash_error(error: flash::Error) -> DeviceError {
    match error {
        flash::Error::Unsupported => DeviceError::Unsupported,
        flash::Error::Busy => DeviceError::Busy,
        flash::Error::OutOfBounds => DeviceError::Capacity,
        flash::Error::Unaligned => DeviceError::InvalidInput,
        flash::Error::Io => DeviceError::Io,
    }
}

/// Reserve whole native sectors that overlap the bootloader trailer. The
/// partition describes raw storage; only boot policy decides the image limit.
pub(crate) fn payload_capacity(geometry: Geometry, trailer: u32) -> Result<u32, DeviceError> {
    let align = geometry.program_size;
    let erase = geometry.erase_size;
    if !align.is_power_of_two()
        || align > 256
        || !erase.is_power_of_two()
        || erase < align
        || !geometry.capacity.is_multiple_of(erase)
        || trailer == 0
    {
        return Err(DeviceError::InvalidState);
    }
    let capacity = geometry
        .capacity
        .checked_sub(trailer)
        .ok_or(DeviceError::InvalidState)?
        / erase
        * erase;
    if capacity < 32 {
        return Err(DeviceError::InvalidState);
    }
    Ok(capacity)
}

pub(crate) fn copy(
    partition: &mut impl Partition,
    trailer: u32,
    source: &mut dyn std::io::Read,
    length: u32,
) -> Result<(), DeviceError> {
    let geometry = partition.geometry();
    let align = geometry.program_size;
    let erase = geometry.erase_size;
    let capacity = payload_capacity(geometry, trailer)?;
    if length < 32 {
        return Err(DeviceError::InvalidInput);
    }
    let padded = length.checked_add(align - 1).ok_or(DeviceError::Capacity)? & !(align - 1);
    if padded > capacity {
        return Err(DeviceError::Capacity);
    }
    // Clear the boot flags in the final sector first, then the rest of the
    // trailer. No old candidate is admitted if the transfer is interrupted.
    let mut metadata = geometry.capacity;
    while metadata > capacity {
        metadata -= erase;
        partition.erase(metadata, erase).map_err(flash_error)?;
    }
    let mut expected = [0xff; 256];
    let mut actual = [0; 256];
    let mut offset = 0;
    while offset < length {
        let count = (length - offset).min(256).min(erase - offset % erase) as usize;
        let span = (count + align as usize - 1) & !(align as usize - 1);
        expected.fill(0xff);
        source
            .read_exact(&mut expected[..count])
            .map_err(|_| DeviceError::Io)?;
        if offset.is_multiple_of(erase) {
            partition.erase(offset, erase).map_err(flash_error)?;
        }
        partition
            .program(offset, &expected[..span])
            .map_err(flash_error)?;
        partition
            .read(offset, &mut actual[..span])
            .map_err(flash_error)?;
        if actual[..span] != expected[..span] {
            return Err(DeviceError::Io);
        }
        offset += count as u32;
    }
    let mut extra = [0];
    loop {
        match source.read(&mut extra) {
            Ok(0) => return Ok(()),
            Ok(_) => return Err(DeviceError::InvalidInput),
            Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(_) => return Err(DeviceError::Io),
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    pub(crate) struct Memory {
        bytes: [u8; 1024],
        erased: bool,
        payload_end: u32,
        metadata_end: u32,
        fail: u8,
    }
    impl Memory {
        pub(crate) fn new() -> Self {
            Self {
                bytes: [0x5a; 1024],
                erased: false,
                payload_end: 768,
                metadata_end: 1024,
                fail: 0,
            }
        }
    }
    pub(crate) const TRAILER_BYTES: u32 = 129;
    impl Partition for Memory {
        fn geometry(&self) -> Geometry {
            Geometry {
                capacity: 1024,
                program_size: 32,
                erase_size: 256,
            }
        }
        fn erase(&mut self, offset: u32, length: u32) -> Result<(), flash::Error> {
            assert_eq!(length, 256);
            assert_eq!(offset % 256, 0);
            assert!(offset < 1024);
            if offset >= self.payload_end {
                if offset == 768 {
                    self.metadata_end = 1024;
                    self.erased = false;
                }
                // The final sector holds the old boot flags and must be
                // cleared before the remaining trailer or any image data.
                assert_eq!(offset + length, self.metadata_end);
                self.metadata_end = offset;
                self.erased = offset == self.payload_end;
                if self.fail == 1 {
                    return Err(flash::Error::Io);
                }
            } else {
                assert!(self.erased);
                if self.fail == 5 {
                    return Err(flash::Error::Io);
                }
            }
            let offset = offset as usize;
            self.bytes[offset..offset + 256].fill(0xff);
            Ok(())
        }
        fn program(&mut self, offset: u32, data: &[u8]) -> Result<(), flash::Error> {
            assert_eq!(offset % 32, 0);
            assert_eq!(data.len() % 32, 0);
            assert!(offset as usize + data.len() <= self.payload_end as usize);
            if self.fail == 2 {
                return Err(flash::Error::Io);
            }
            let destination = &mut self.bytes[offset as usize..offset as usize + data.len()];
            assert!(destination
                .iter()
                .zip(data)
                .all(|(old, new)| old & new == *new));
            destination.copy_from_slice(data);
            Ok(())
        }
        fn read(&mut self, offset: u32, data: &mut [u8]) -> Result<(), flash::Error> {
            if self.fail == 3 {
                return Err(flash::Error::Io);
            }
            data.copy_from_slice(&self.bytes[offset as usize..offset as usize + data.len()]);
            if self.fail == 4 {
                data[0] ^= 1;
            }
            Ok(())
        }
    }
    #[test]
    fn capacity_reserves_all_trailer_sectors() {
        let geometry = Memory::new().geometry();
        assert_eq!(payload_capacity(geometry, TRAILER_BYTES), Ok(768));
        assert_eq!(payload_capacity(geometry, 257), Ok(512));
        for trailer in [0, 1024, 1025, u32::MAX] {
            assert_eq!(
                payload_capacity(geometry, trailer),
                Err(DeviceError::InvalidState)
            );
        }
        let invalid = Geometry {
            erase_size: 0,
            ..geometry
        };
        assert_eq!(
            payload_capacity(invalid, TRAILER_BYTES),
            Err(DeviceError::InvalidState)
        );
    }
    #[test]
    fn boot_policy_clears_the_complete_trailer_before_programming() {
        let mut partition = Memory::new();
        partition.payload_end = 512;
        copy(&mut partition, 257, &mut &[0x39; 33][..], 33).unwrap();
        assert_eq!(&partition.bytes[..33], &[0x39; 33]);
        assert_eq!(&partition.bytes[33..256], &[0xff; 223]);
        assert_eq!(&partition.bytes[256..512], &[0x5a; 256]);
        assert_eq!(&partition.bytes[512..], &[0xff; 512]);
    }
    #[test]
    fn fragmented_input_tail_padding_and_metadata_exclusion() {
        struct Fragments<'a>(&'a [u8], bool);
        impl std::io::Read for Fragments<'_> {
            fn read(&mut self, output: &mut [u8]) -> std::io::Result<usize> {
                if self.0.is_empty() && self.1 {
                    self.1 = false;
                    return Err(std::io::ErrorKind::Interrupted.into());
                }
                let length = output.len().min(7);
                std::io::Read::read(&mut self.0, &mut output[..length])
            }
        }
        for length in [32, 255, 256, 257, 737, 768] {
            let data = [0x39; 768];
            let mut slot = Memory::new();
            copy(
                &mut slot,
                TRAILER_BYTES,
                &mut Fragments(&data[..length], true),
                length as u32,
            )
            .unwrap();
            assert_eq!(&slot.bytes[..length], &data[..length]);
            let erased_end = length.div_ceil(256) * 256;
            assert!(slot.bytes[length..erased_end]
                .iter()
                .all(|byte| *byte == 0xff));
            assert!(slot.bytes[erased_end..768].iter().all(|byte| *byte == 0x5a));
            assert!(slot.bytes[768..].iter().all(|byte| *byte == 0xff));
        }
    }
    #[test]
    fn interrupted_transfer_after_a_complete_block_can_be_replaced() {
        let mut slot = Memory::new();
        assert_eq!(
            copy(&mut slot, TRAILER_BYTES, &mut &[0x39; 300][..], 512),
            Err(DeviceError::Io)
        );
        assert_eq!(&slot.bytes[..256], &[0x39; 256]);
        assert_eq!(&slot.bytes[256..768], &[0x5a; 512]);
        copy(&mut slot, TRAILER_BYTES, &mut &[0x51; 512][..], 512).unwrap();
        assert_eq!(&slot.bytes[..512], &[0x51; 512]);
        assert_eq!(&slot.bytes[512..768], &[0x5a; 256]);
        assert_eq!(&slot.bytes[768..], &[0xff; 256]);
    }
    #[test]
    fn bounds_transfer_errors_and_readback_mismatch_refuse_completion() {
        for (length, error) in [
            (0, DeviceError::InvalidInput),
            (31, DeviceError::InvalidInput),
            (769, DeviceError::Capacity),
            (u32::MAX, DeviceError::Capacity),
        ] {
            let mut slot = Memory::new();
            assert_eq!(
                copy(&mut slot, TRAILER_BYTES, &mut &b""[..], length),
                Err(error)
            );
            assert!(!slot.erased);
        }
        for (input, error) in [(31, DeviceError::Io), (33, DeviceError::InvalidInput)] {
            assert_eq!(
                copy(
                    &mut Memory::new(),
                    TRAILER_BYTES,
                    &mut &[0; 33][..input],
                    32
                ),
                Err(error)
            );
        }
        for fail in 1..=5 {
            let mut slot = Memory::new();
            slot.fail = fail;
            assert_eq!(
                copy(&mut slot, TRAILER_BYTES, &mut &[0; 32][..], 32),
                Err(DeviceError::Io)
            );
        }
    }
}
