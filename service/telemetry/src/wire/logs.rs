//! Version-one compact log batches on the collector's newline-delimited stream.
//!
//! Every length describes one complete defmt RZCOBS record in `data`. The
//! dictionary identity identifies the exact firmware's decoding dictionary;
//! a source revision alone is not sufficient. `dropped` is the cumulative,
//! saturating count of producer rejections and retired transport records.
use std::fmt::Write;
use std::io;
use text::Text;

pub const MAX_BYTES: usize = 256;
pub const MAX_RECORDS: usize = 16;
/// Includes hexadecimal expansion, a 32-byte identity, record lengths and the
/// largest decimal drop count. No allocation or truncation is permitted.
pub const FRAME_BYTES: usize = 768;

/// Encode complete records, or an empty batch carrying an updated loss count.
/// Invalid sizes and boundaries are rejected before a frame is returned.
pub fn frame(
    firmware: &[u8; 32],
    dropped: u64,
    lengths: &[u16],
    data: &[u8],
) -> io::Result<Text<FRAME_BYTES>> {
    if data.len() > MAX_BYTES
        || lengths.len() > MAX_RECORDS
        || lengths.contains(&0)
        || lengths
            .iter()
            .map(|length| usize::from(*length))
            .sum::<usize>()
            != data.len()
    {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let mut out = Text::new();
    out.write_str("{\"v\":1,\"kind\":\"logs\",\"encoding\":\"defmt-rzcobs\",\"firmware\":\"")
        .and_then(|()| hex(&mut out, firmware))
        .and_then(|()| write!(out, "\",\"dropped\":{dropped},\"lengths\":["))
        .and_then(|()| {
            for (index, length) in lengths.iter().enumerate() {
                if index != 0 {
                    out.write_char(',')?;
                }
                write!(out, "{length}")?;
            }
            out.write_str("],\"data\":\"")
        })
        .and_then(|()| hex(&mut out, data))
        .and_then(|()| out.write_str("\"}\n"))
        .map_err(|_| io::ErrorKind::InvalidData)?;
    Ok(out)
}

fn hex(out: &mut impl Write, bytes: &[u8]) -> std::fmt::Result {
    const DIGITS: &[u8; 16] = b"0123456789abcdef";
    for byte in bytes {
        out.write_char(char::from(DIGITS[usize::from(byte >> 4)]))?;
        out.write_char(char::from(DIGITS[usize::from(byte & 15)]))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn newline_protocol_carries_exact_identity_boundaries_and_binary_payload() {
        let encoded = frame(&[0xab; 32], 7, &[2, 3], &[0, b'\n', 0xff, b'"', b'\\']).unwrap();
        let expected = concat!(
            "{\"v\":1,\"kind\":\"logs\",\"encoding\":\"defmt-rzcobs\",\"firmware\":\"",
            "abababababababababababababababababababababababababababababababab",
            "\",\"dropped\":7,\"lengths\":[2,3],\"data\":\"000aff225c\"}\n",
        );
        assert_eq!(encoded.bytes(), expected.as_bytes());
        assert_eq!(
            encoded
                .bytes()
                .iter()
                .filter(|byte| **byte == b'\n')
                .count(),
            1
        );
    }

    #[test]
    fn full_payload_and_maximum_loss_fit_without_truncation() {
        let encoded = frame(
            &[0xff; 32],
            u64::MAX,
            &[16; MAX_RECORDS],
            &[0xff; MAX_BYTES],
        )
        .unwrap();
        assert_eq!(encoded.bytes().len(), 739);
        assert!(encoded.bytes().ends_with(b"ff\"}\n"));
        assert!(encoded.bytes().len() <= FRAME_BYTES);
        assert!(frame(&[0; 32], u64::MAX, &[256], &[0; MAX_BYTES]).is_ok());
    }

    #[test]
    fn malformed_boundaries_and_oversize_payloads_are_rejected() {
        for (lengths, data) in [
            (vec![0], vec![]),
            (vec![1], vec![]),
            (vec![], vec![1]),
            (vec![1, 2], vec![1, 2]),
            (vec![1; MAX_RECORDS + 1], vec![1; MAX_RECORDS + 1]),
            (vec![257], vec![1; MAX_BYTES + 1]),
        ] {
            assert_eq!(
                frame(&[0; 32], 0, &lengths, &data).err().unwrap().kind(),
                io::ErrorKind::InvalidInput,
            );
        }
        let empty = frame(&[0; 32], 9, &[], &[]).unwrap();
        assert!(empty
            .bytes()
            .ends_with(b"\"dropped\":9,\"lengths\":[],\"data\":\"\"}\n"));
    }
}
