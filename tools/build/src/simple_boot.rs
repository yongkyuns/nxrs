//! Repack the ESP32-S3 Simple Boot image at flash offset zero.
use crate::{reuse, Result};
use std::{fs, path::Path};

const PAGE: usize = 0x10000;
const IROM_ALIGNMENT: usize = 0x100;
const HEADER: usize = 24;
const MAX_FLASH: usize = 32 * 1024 * 1024;
const RECORD: usize = 8;
const IROM: std::ops::Range<usize> = 0x4200_0000..0x4400_0000;
const DROM: std::ops::Range<usize> = 0x3c00_0000..0x3e00_0000;

struct Segment<'a> {
    address: usize,
    data: &'a [u8],
}

struct Image<'a> {
    ram: &'a [u8],
    irom: Segment<'a>,
    drom: Segment<'a>,
}

fn segment<'a>(image: &'a [u8], cursor: &mut usize) -> Result<Segment<'a>> {
    let header = image
        .get(*cursor..*cursor + RECORD)
        .ok_or("truncated Simple Boot segment header")?;
    let address = u32::from_le_bytes(header[..4].try_into().unwrap()) as usize;
    let len = u32::from_le_bytes(header[4..].try_into().unwrap()) as usize;
    *cursor += RECORD;
    let data = image
        .get(*cursor..)
        .and_then(|rest| rest.get(..len))
        .filter(|_| len.is_multiple_of(4))
        .ok_or("invalid Simple Boot segment size")?;
    *cursor += len;
    Ok(Segment { address, data })
}

fn mapped<'a>(
    image: &'a [u8],
    cursor: &mut usize,
    range: std::ops::Range<usize>,
) -> Result<Segment<'a>> {
    let pad = segment(image, cursor)?;
    if pad.address != 0 || pad.data.iter().any(|&byte| byte != 0) {
        return Err("expected a zero-filled Simple Boot padding record".into());
    }
    let start = *cursor + RECORD;
    let mapped = segment(image, cursor)?;
    if !range.contains(&mapped.address)
        || mapped.data.is_empty()
        || mapped.address + mapped.data.len() > range.end
        || mapped.address % PAGE != start % PAGE
    {
        return Err("invalid Simple Boot flash segment mapping".into());
    }
    Ok(mapped)
}

impl<'a> Image<'a> {
    fn parse(data: &'a [u8]) -> Result<Self> {
        if !(HEADER..=MAX_FLASH).contains(&data.len())
            || data[0] != 0xe9
            || data[12..14] != [9, 0]
            || data[23] != 0
            // Leave room in the native loader scan for both mappings and their padding.
            || !(1..=10).contains(&data[1])
        {
            return Err("expected an unsigned ESP32-S3 Simple Boot image".into());
        }
        let mut cursor = HEADER;
        let mut checksum = 0xef;
        for _ in 0..data[1] {
            let ram = segment(data, &mut cursor)?;
            if ![
                0x3fc8_8000..0x3fd0_0000,
                0x4037_0000..0x403e_0000,
                0x5000_0000..0x5000_2000,
                0x600f_e000..0x6010_0000,
            ]
            .iter()
            .any(|range| range.contains(&ram.address) && ram.address + ram.data.len() <= range.end)
            {
                return Err("invalid Simple Boot RAM segment".into());
            }
            for &byte in ram.data {
                checksum ^= byte;
            }
        }
        cursor = (cursor + 16) & !15;
        let ram = data
            .get(..cursor)
            .filter(|ram| ram[cursor - 1] == checksum)
            .ok_or("invalid Simple Boot ROM checksum")?;
        let irom = mapped(data, &mut cursor, IROM)?;
        let drom = mapped(data, &mut cursor, DROM)?;
        if cursor != data.len()
            || !drom.address.is_multiple_of(PAGE)
            || irom.address % PAGE + irom.data.len() > irom.data.len().next_multiple_of(PAGE)
            // The instruction and data windows share the same MMU entries.
            || irom.address + irom.data.len() - IROM.start > drom.address - DROM.start
        {
            return Err("unsupported Simple Boot flash layout".into());
        }
        Ok(Self { ram, irom, drom })
    }

    fn offset(&self, baseline_size: usize) -> usize {
        let available = (self.ram.len() + 2 * RECORD).next_multiple_of(IROM_ALIGNMENT);
        let offset = available % PAGE;
        let size = payload_start(available + self.irom.data.len(), self.drom.address)
            + self.drom.data.len();
        if offset + self.irom.data.len() <= self.irom.data.len().next_multiple_of(PAGE)
            && size < baseline_size
        {
            offset
        } else {
            0
        }
    }

    fn pack(&self) -> Vec<u8> {
        let mut image = self.ram.to_vec();
        for mapped in [&self.irom, &self.drom] {
            let start = payload_start(image.len(), mapped.address);
            let padding = start - image.len() - 2 * RECORD;
            image.extend(0u32.to_le_bytes());
            image.extend((padding as u32).to_le_bytes());
            image.resize(start - RECORD, 0);
            image.extend((mapped.address as u32).to_le_bytes());
            image.extend((mapped.data.len() as u32).to_le_bytes());
            image.extend(mapped.data);
        }
        image
    }
}

fn payload_start(cursor: usize, address: usize) -> usize {
    let earliest = cursor + 2 * RECORD;
    earliest + (address % PAGE + PAGE - earliest % PAGE) % PAGE
}

fn read_image(path: &Path) -> Result<Vec<u8>> {
    fs::read(path).map_err(|e| format!("{}: {e}", path.display()))
}

/// Make has already made a normal image. A successful return leaves Make's
/// ELF and both image artifacts from the same link.
pub fn compact(
    nuttx: &Path,
    merged: bool,
    mut relink: impl FnMut(usize) -> Result<()>,
) -> Result<usize> {
    let raw = nuttx.join("nuttx.bin");
    let baseline = read_image(&raw)?;
    let stock = match Image::parse(&baseline) {
        Ok(stock) if stock.irom.address.is_multiple_of(PAGE) => stock,
        _ => {
            println!("Simple Boot layout: kept stock image (unsupported flash layout)");
            return Ok(0);
        }
    };
    let offset = stock.offset(baseline.len());
    if offset == 0 {
        println!("Simple Boot layout: kept stock image (no safe size reduction)");
        return Ok(0);
    }

    let merged_image = merged.then(|| nuttx.join("nuttx.merged.bin"));
    let prepare_candidate = (|| -> Result<_> {
        relink(offset)?;
        let candidate = read_image(&raw)?;
        let relocated = Image::parse(&candidate)?;
        if relocated.irom.address != stock.irom.address + offset {
            return Err("Simple Boot linker did not apply the requested IROM offset".into());
        }
        let packed = relocated.pack();
        if packed.len() >= baseline.len() {
            return Err("relocation did not reduce size".into());
        }
        let padded = if let Some(path) = &merged_image {
            let flash = read_image(path)?;
            if !flash
                .strip_prefix(candidate.as_slice())
                .is_some_and(|suffix| suffix.iter().all(|&byte| byte == 0xff))
            {
                return Err("expected a single Simple Boot image in the QEMU flash file".into());
            }
            let mut padded = packed.clone();
            padded.resize(flash.len(), 0xff);
            Some(padded)
        } else {
            None
        };
        Ok((packed, padded))
    })();
    let (packed, padded) = match prepare_candidate {
        Ok(images) => images,
        Err(reason) => {
            relink(0).map_err(|error| {
                format!("Simple Boot compaction failed: {reason}\nRestoring stock layout failed: {error}")
            })?;
            println!("Simple Boot layout: kept stock image ({reason})");
            return Ok(0);
        }
    };
    if let Some((path, padded)) = merged_image.zip(padded) {
        reuse::write_if_changed(&path, &padded)?;
    }
    reuse::write_if_changed(&raw, &packed)?;
    println!(
        "Simple Boot layout: {} -> {} bytes",
        baseline.len(),
        packed.len()
    );
    Ok(offset)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ram_prefix(size: usize) -> Vec<u8> {
        let mut ram = vec![0; size];
        ram[0] = 0xe9;
        ram[1] = 1;
        ram[12] = 9;
        let len = (size - HEADER - RECORD - 4) as u32;
        ram[24..28].copy_from_slice(&0x3fc9_0000u32.to_le_bytes());
        ram[28..32].copy_from_slice(&len.to_le_bytes());
        ram[size - 1] = 0xef;
        ram
    }

    #[test]
    fn uses_the_first_safe_page_and_preserves_both_payloads_and_the_rom_prefix() {
        let ram = ram_prefix(80_592);
        let text = vec![71; 686_704];
        let rodata = vec![12; 68_952];
        let mut image = Image {
            ram: &ram,
            irom: Segment {
                address: 0x4201_0000,
                data: &text,
            },
            drom: Segment {
                address: 0x3c0d_0000,
                data: &rodata,
            },
        };
        let baseline = image.pack();
        assert_eq!(baseline.len(), 920_920);
        let offset = Image::parse(&baseline).unwrap().offset(baseline.len());
        assert_eq!(offset, 0x3b00);
        image.irom.address += offset;
        let packed = image.pack();
        let result = Image::parse(&packed).unwrap();
        assert_eq!(baseline.len() - packed.len(), PAGE);
        assert_eq!(result.ram, ram);
        assert_eq!(result.irom.address, 0x4201_3b00);
        assert_eq!(result.drom.address, 0x3c0d_0000);
        assert_eq!(result.irom.data, text);
        assert_eq!(result.drom.data, rodata);
    }

    #[test]
    fn skips_a_layout_that_would_require_an_extra_irom_page() {
        let ram = ram_prefix(47_632);
        let text = vec![71; 577_492];
        let image = Image {
            ram: &ram,
            irom: Segment {
                address: 0x4201_0000,
                data: &text,
            },
            drom: Segment {
                address: 0x3c0b_0000,
                data: &[1; 4],
            },
        };
        let baseline = image.pack();
        assert_eq!(Image::parse(&baseline).unwrap().offset(baseline.len()), 0);
    }

    fn small_stock_image(ram: &[u8]) -> Vec<u8> {
        Image {
            ram,
            irom: Segment {
                address: 0x4201_0000,
                data: &[1; 4],
            },
            drom: Segment {
                address: 0x3c02_0000,
                data: &[2; 4],
            },
        }
        .pack()
    }

    #[test]
    fn restores_stock_after_a_failed_candidate_validation() {
        let out = crate::TempDir::new(&std::env::temp_dir()).unwrap();
        let raw = out.0.join("nuttx.bin");
        let stock = small_stock_image(&ram_prefix(64));
        fs::write(&raw, &stock).unwrap();
        let mut offsets = Vec::new();
        let result = compact(&out.0, false, |offset| {
            offsets.push(offset);
            let image = if offset == 0 {
                stock.as_slice()
            } else {
                b"bad"
            };
            fs::write(&raw, image).map_err(|error| error.to_string())
        });
        assert_eq!(result.unwrap(), 0);
        assert_eq!(offsets, [IROM_ALIGNMENT, 0]);
        assert_eq!(fs::read(raw).unwrap(), stock);
    }

    #[test]
    fn rejects_truncation_modified_padding_checksum_and_mapping() {
        let ram = ram_prefix(64);
        let packed = small_stock_image(&ram);
        assert!(Image::parse(&packed).is_ok());
        assert!(Image::parse(&packed[..packed.len() - 1]).is_err());
        for index in [23, HEADER + RECORD, ram.len() + RECORD, PAGE - RECORD] {
            let mut changed = packed.clone();
            changed[index] ^= 1;
            assert!(
                Image::parse(&changed).is_err(),
                "accepted mutation at {index}"
            );
        }
    }
}
