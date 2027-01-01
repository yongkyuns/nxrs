//! Bounded inactive-slot transfer. No image parser or cryptography lives here.
use crate::DeviceError;

pub(crate) trait Slot {
    fn capacity(&self) -> u32;
    fn alignment(&self) -> u32;
    fn erase_size(&self) -> u32;
    fn erase_metadata(&mut self) -> Result<(), DeviceError>;
    fn erase_sector(&mut self, offset: u32) -> Result<(), DeviceError>;
    fn write(&mut self, offset: u32, data: &[u8]) -> Result<(), DeviceError>;
    fn read(&mut self, offset: u32, data: &mut [u8]) -> Result<(), DeviceError>;
}

pub(crate) fn copy(
    slot: &mut impl Slot,
    source: &mut dyn std::io::Read,
    length: u32,
) -> Result<(), DeviceError> {
    let align = slot.alignment();
    let erase = slot.erase_size();
    if align == 0
        || !align.is_power_of_two()
        || align > 256
        || !erase.is_power_of_two()
        || erase < align
        || !slot.capacity().is_multiple_of(erase)
    {
        return Err(DeviceError::InvalidState);
    }
    if length < 32 {
        return Err(DeviceError::InvalidInput);
    }
    let padded = length.checked_add(align - 1).ok_or(DeviceError::Capacity)? & !(align - 1);
    if padded > slot.capacity() {
        return Err(DeviceError::Capacity);
    }
    // Clear the prior candidate's boot metadata before receiving any data.
    // Erase only sectors used by this payload; each receives transport progress
    // between native erase and write operations.
    slot.erase_metadata()?;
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
            slot.erase_sector(offset)?;
        }
        slot.write(offset, &expected[..span])?;
        slot.read(offset, &mut actual[..span])?;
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
        fail: u8,
    }
    impl Memory {
        pub(crate) fn new() -> Self {
            Self {
                bytes: [0x5a; 1024],
                erased: false,
                fail: 0,
            }
        }
    }
    impl Slot for Memory {
        fn capacity(&self) -> u32 {
            768
        }
        fn alignment(&self) -> u32 {
            32
        }
        fn erase_size(&self) -> u32 {
            256
        }
        fn erase_metadata(&mut self) -> Result<(), DeviceError> {
            self.erased = true;
            if self.fail == 1 {
                return Err(DeviceError::Io);
            }
            self.bytes[768..].fill(0xff);
            Ok(())
        }
        fn erase_sector(&mut self, offset: u32) -> Result<(), DeviceError> {
            assert!(self.erased);
            assert_eq!(offset % 256, 0);
            assert!(offset < 768);
            if self.fail == 5 {
                return Err(DeviceError::Io);
            }
            let offset = offset as usize;
            self.bytes[offset..offset + 256].fill(0xff);
            Ok(())
        }
        fn write(&mut self, offset: u32, data: &[u8]) -> Result<(), DeviceError> {
            assert_eq!(offset % 32, 0);
            assert_eq!(data.len() % 32, 0);
            assert!(offset as usize + data.len() <= 768);
            if self.fail == 2 {
                return Err(DeviceError::Io);
            }
            let destination = &mut self.bytes[offset as usize..offset as usize + data.len()];
            assert!(destination
                .iter()
                .zip(data)
                .all(|(old, new)| old & new == *new));
            destination.copy_from_slice(data);
            Ok(())
        }
        fn read(&mut self, offset: u32, data: &mut [u8]) -> Result<(), DeviceError> {
            if self.fail == 3 {
                return Err(DeviceError::Io);
            }
            data.copy_from_slice(&self.bytes[offset as usize..offset as usize + data.len()]);
            if self.fail == 4 {
                data[0] ^= 1;
            }
            Ok(())
        }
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
            copy(&mut slot, &mut &[0x39; 300][..], 512),
            Err(DeviceError::Io)
        );
        assert_eq!(&slot.bytes[..256], &[0x39; 256]);
        assert_eq!(&slot.bytes[256..768], &[0x5a; 512]);
        copy(&mut slot, &mut &[0x51; 512][..], 512).unwrap();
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
            assert_eq!(copy(&mut slot, &mut &b""[..], length), Err(error));
            assert!(!slot.erased);
        }
        for (input, error) in [(31, DeviceError::Io), (33, DeviceError::InvalidInput)] {
            assert_eq!(
                copy(&mut Memory::new(), &mut &[0; 33][..input], 32),
                Err(error)
            );
        }
        for fail in 1..=5 {
            let mut slot = Memory::new();
            slot.fail = fail;
            assert_eq!(copy(&mut slot, &mut &[0; 32][..], 32), Err(DeviceError::Io));
        }
    }
}
