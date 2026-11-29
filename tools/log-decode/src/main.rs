//! Decode the bounded collector envelope with its exact final-ELF dictionary.
#![forbid(unsafe_code)]

use defmt_decoder::{Encoding, Table};
use object::{Object, ObjectSection, ObjectSymbol};
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::io::{self, BufRead, Read, Write};

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

/// Versioned canonical digest of every dictionary section and symbol, including
/// bitflags data, timestamp formats, IDs, encoding and wire version. Executable
/// addresses, unrelated symbols and the embedded digest itself are excluded.
fn dictionary_id(bytes: &[u8]) -> Result<[u8; 32]> {
    Table::parse(bytes)?.ok_or("ELF has no defmt dictionary")?;
    let elf = object::File::parse(bytes)?;
    let mut sections = Vec::new();
    let mut indices = Vec::new();
    for section in elf.sections() {
        let name = section.name()?;
        if name == ".defmt" || name.starts_with(".defmt.") {
            indices.push(section.index());
            sections.push((name, section.address(), section.data()?));
        }
    }
    sections.sort();
    let mut symbols = Vec::new();
    for symbol in elf.symbols() {
        let name = symbol.name()?;
        if name.is_empty() || name == "$d" || name.starts_with("$d.") {
            continue;
        }
        if symbol
            .section_index()
            .is_some_and(|index| indices.contains(&index))
        {
            symbols.push((name, symbol.address(), symbol.size()));
        } else if name.trim_matches('"').starts_with("_defmt_version_ = ")
            || name.starts_with("_defmt_encoding_ = ")
        {
            // These symbols describe metadata; their executable addresses are
            // irrelevant and may change when the digest bytes are embedded.
            symbols.push((name, 0, 0));
        }
    }
    symbols.sort();
    let mut hash = Sha256::new();
    hash.update(b"nxrs-defmt-dictionary-v1\0");
    hash.update([u8::from(elf.is_64()), u8::from(elf.is_little_endian())]);
    field(&mut hash, format!("{:?}", elf.architecture()).as_bytes());
    hash.update((sections.len() as u64).to_le_bytes());
    for (name, address, data) in sections {
        field(&mut hash, name.as_bytes());
        hash.update(address.to_le_bytes());
        field(&mut hash, data);
    }
    hash.update((symbols.len() as u64).to_le_bytes());
    for (name, address, size) in symbols {
        field(&mut hash, name.as_bytes());
        hash.update(address.to_le_bytes());
        hash.update(size.to_le_bytes());
    }
    Ok(hash.finalize().into())
}

fn field(hash: &mut Sha256, bytes: &[u8]) {
    hash.update((bytes.len() as u64).to_le_bytes());
    hash.update(bytes);
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn unhex(text: &str) -> Result<Vec<u8>> {
    if text.len() % 2 != 0
        || !text
            .bytes()
            .all(|ch| ch.is_ascii_digit() || (b'a'..=b'f').contains(&ch))
    {
        return Err("expected lowercase hexadecimal bytes".into());
    }
    text.as_bytes()
        .chunks_exact(2)
        .map(|pair| {
            let digit = |ch: u8| {
                if ch <= b'9' {
                    ch - b'0'
                } else {
                    ch - b'a' + 10
                }
            };
            Ok(digit(pair[0]) * 16 + digit(pair[1]))
        })
        .collect()
}

fn verified_table(bytes: &[u8]) -> Result<(Table, String)> {
    let expected = dictionary_id(bytes)?;
    let elf = object::File::parse(bytes)?;
    let embedded = elf
        .section_by_name(".nxrs_log_identity")
        .ok_or("ELF has no embedded log dictionary identity")?
        .data()?;
    if embedded != expected || expected == [0; 32] {
        return Err(
            "ELF dictionary does not match its embedded identity; use the completed pilot build"
                .into(),
        );
    }
    let table = Table::parse(bytes)?.ok_or("ELF has no defmt dictionary")?;
    if table.encoding() != Encoding::Rzcobs {
        return Err("collector logs require the defmt-rzcobs encoding".into());
    }
    Ok((table, hex(&expected)))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Batch {
    v: u32,
    kind: String,
    encoding: String,
    firmware: String,
    dropped: u64,
    lengths: Vec<usize>,
    data: String,
}

impl Batch {
    fn records(&self, expected: &str) -> Result<Vec<Vec<u8>>> {
        if self.v != 1 || self.kind != "logs" || self.encoding != "defmt-rzcobs" {
            return Err("unsupported log envelope".into());
        }
        // Check before giving a single record to the defmt decoder. Valid defmt
        // bytes alone do not detect the wrong dictionary.
        if self.firmware != expected {
            return Err("log dictionary mismatch: select the exact firmware ELF".into());
        }
        if self.data.len() > 512
            || self.lengths.len() > 16
            || self
                .lengths
                .iter()
                .any(|&length| length == 0 || length > 256)
        {
            return Err("log batch exceeds its protocol bound".into());
        }
        let bytes = unhex(&self.data)?;
        if self.lengths.iter().sum::<usize>() != bytes.len() {
            return Err("log record lengths do not cover the payload".into());
        }
        let mut offset = 0;
        Ok(self
            .lengths
            .iter()
            .map(|&length| {
                let record = bytes[offset..offset + length].to_vec();
                offset += length;
                record
            })
            .collect())
    }
}

fn decode(table: &Table, record: &[u8]) -> Result<String> {
    let encoded = record.strip_suffix(&[0]).ok_or("truncated defmt record")?;
    // The encoder's very first record has one stream synchronization separator.
    let encoded = encoded.strip_prefix(&[0]).unwrap_or(encoded);
    if encoded.is_empty() {
        return Err("empty defmt record".into());
    }
    let raw = rzcobs::decode(encoded).map_err(|_| "malformed rzCOBS record")?;
    let (frame, consumed) = table.decode(&raw)?;
    validate_payload(encoded, &raw, consumed)?;
    Ok(match frame.level() {
        Some(level) => format!("[{level:?}] {}", frame.display_message()),
        None => frame.display_message().to_string(),
    })
}

fn validate_payload(encoded: &[u8], raw: &[u8], consumed: usize) -> Result<()> {
    // Upstream's stream decoder ignores Table::decode's consumed count. Reject
    // appended data while preserving the legitimate zero padding in rzCOBS.
    // Re-encoding the actual defmt payload checks the canonical packet without
    // writing a second codec or mistaking padding for another log argument.
    if consumed > raw.len() || rzcobs::encode(&raw[..consumed]) != encoded {
        return Err("defmt record contains trailing data or noncanonical padding".into());
    }
    Ok(())
}

fn stream(
    table: &Table,
    identity: &str,
    source: impl BufRead,
    mut output: impl Write,
) -> Result<()> {
    let mut source = source;
    let mut line = Vec::new();
    loop {
        line.clear();
        // The wire contract caps frames at 768 bytes. Do not let an untrusted
        // capture allocate an unbounded line before envelope validation.
        let count = (&mut source).take(769).read_until(b'\n', &mut line)?;
        if count == 0 {
            break;
        }
        if count > 768 || line.last() != Some(&b'\n') {
            return Err("incomplete or oversized collector frame".into());
        }
        let value: serde_json::Value = serde_json::from_slice(&line)?;
        if value.get("kind").and_then(|kind| kind.as_str()) == Some("summary") {
            output.write_all(&line)?;
            continue;
        }
        let batch: Batch = serde_json::from_value(value)?;
        let records = batch.records(identity)?;
        // Validate the complete batch before printing any of its messages.
        let messages = records
            .iter()
            .map(|record| decode(table, record))
            .collect::<Result<Vec<_>>>()?;
        writeln!(
            output,
            "[logs] dropped={} records={}",
            batch.dropped,
            messages.len()
        )?;
        for message in messages {
            writeln!(output, "{message}")?;
        }
    }
    Ok(())
}

fn main() -> Result<()> {
    let mut args = std::env::args().skip(1);
    let first = args
        .next()
        .ok_or("usage: nxrs-log-decode identity ELF | verify ELF | ELF JSONL")?;
    if first == "identity" || first == "verify" {
        let bytes = std::fs::read(args.next().ok_or("expected final ELF")?)?;
        if args.next().is_some() {
            return Err("unexpected argument".into());
        }
        let identity = if first == "identity" {
            hex(&dictionary_id(&bytes)?)
        } else {
            verified_table(&bytes)?.1
        };
        println!("{identity}");
    } else {
        let bytes = std::fs::read(first)?;
        let path = args
            .next()
            .ok_or("expected collector JSONL capture or - for stdin")?;
        if args.next().is_some() {
            return Err("unexpected argument".into());
        }
        let (table, identity) = verified_table(&bytes)?;
        if path == "-" {
            stream(&table, &identity, io::stdin().lock(), io::stdout().lock())?;
        } else {
            stream(
                &table,
                &identity,
                io::BufReader::new(std::fs::File::open(path)?),
                io::stdout().lock(),
            )?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn batch() -> Batch {
        Batch {
            v: 1,
            kind: "logs".into(),
            encoding: "defmt-rzcobs".into(),
            firmware: "01".repeat(32),
            dropped: 7,
            lengths: vec![3, 2],
            data: "0301000200".into(),
        }
    }

    #[test]
    fn rejects_the_wrong_dictionary_before_record_decode() {
        let record = batch();
        assert_eq!(
            record.records(&record.firmware).unwrap(),
            [vec![3, 1, 0], vec![2, 0]]
        );
        assert!(record
            .records(&"02".repeat(32))
            .unwrap_err()
            .to_string()
            .contains("dictionary mismatch"));
    }

    #[test]
    fn rejects_incomplete_lengths_invalid_hex_and_unsupported_schema() {
        let mut record = batch();
        record.lengths = vec![3];
        assert!(record.records(&record.firmware).is_err());
        record.lengths = vec![3, 2];
        record.data = "GG01000200".into();
        assert!(record.records(&record.firmware).is_err());
        record.data = "0301000200".into();
        record.v = 2;
        assert!(record.records(&record.firmware).is_err());
    }

    #[test]
    fn loss_only_frames_are_valid_and_excess_payload_is_not() {
        let mut record = batch();
        record.lengths.clear();
        record.data.clear();
        assert!(record.records(&record.firmware).unwrap().is_empty());
        record.lengths = vec![257];
        record.data = "01".repeat(257);
        assert!(record.records(&record.firmware).is_err());
    }

    #[test]
    fn trailing_payload_is_rejected_even_when_stream_decoder_would_ignore_it() {
        // Concrete fixture packets: the second appends aa after a u32 argument.
        let good = unhex("0402016a7f").unwrap();
        let bad = unhex("0402016aaa7d").unwrap();
        let raw_good = rzcobs::decode(&good).unwrap();
        let raw_bad = rzcobs::decode(&bad).unwrap();
        assert_eq!(&raw_good[..8], &raw_bad[..8]);
        assert!(validate_payload(&good, &raw_good, 8).is_ok());
        assert!(validate_payload(&bad, &raw_bad, 8).is_err());
        for length in 2..=256 {
            let payload: Vec<u8> = (0..length).map(|n| (n % 13) as u8).collect();
            let encoded = rzcobs::encode(&payload);
            let padded = rzcobs::decode(&encoded).unwrap();
            assert!(validate_payload(&encoded, &padded, payload.len()).is_ok());
        }
    }
}
