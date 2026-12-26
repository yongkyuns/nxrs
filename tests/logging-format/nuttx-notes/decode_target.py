#!/usr/bin/env python3
"""Decode this fixture's native notes using its ABI witness and matching ELF.

This intentionally accepts only the study's known formats. It is an independent
corpus verifier, not a general NuttX trace/printf decoder. No third-party modules.
"""
import argparse
import hashlib
import json
from pathlib import Path
import re
import struct


LAYOUT_KEYS = (
    "magic", "header_bytes", "common_bytes", "record_base_bytes", "data_offset",
    "format_offset", "ip_offset", "tag_offset", "type_offset", "pointer_bytes",
    "clock_bytes", "time_offset", "pid_bytes", "pid_offset", "printf_note_type",
    "info_tag", "long_bytes", "int_bytes", "double_bytes", "long_long_bytes",
)
FORMATS = (
    "link online",
    "seq=%u sat=%u rssi=%d uptime=%llu",
    "lat=%.6g hdop=%.2g",
    "state=Online { attempts: %u, registered: %s }",
    "tag=%s",
)
MESSAGES = (
    "link online",
    "seq=42 sat=12 rssi=-73 uptime=10000000001",
    "lat=43.6426 hdop=0.85",
    "state=Online { attempts: 3, registered: true }",
    "tag=net-ready",
)


class ElfStrings:
    def __init__(self, path):
        self.blob = Path(path).read_bytes()
        ident = self.blob[:16]
        if ident[:4] != b"\x7fELF" or ident[4] not in (1, 2) or ident[5] not in (1, 2):
            raise ValueError("Expected an ELF32/ELF64 file")
        self.bits = 32 if ident[4] == 1 else 64
        self.endian = "<" if ident[5] == 1 else ">"
        header = struct.unpack_from(self.endian + (
            "HHIIIIIHHHHHH" if self.bits == 32 else "HHIQQQIHHHHHH"), self.blob, 16)
        shoff, shentsize, shnum, shstrndx = header[5], header[10], header[11], header[12]
        if not shnum or shstrndx >= shnum:
            raise ValueError("Extended ELF section numbering is not supported by this fixture")
        section_format = self.endian + ("IIIIIIIIII" if self.bits == 32 else "IIQQQQIIQQ")
        self.sections = [struct.unpack_from(section_format, self.blob, shoff + i * shentsize)
                         for i in range(shnum)]
        names = self.sections[shstrndx]
        self.names = self.blob[names[4]:names[4] + names[5]]

    def at(self, address):
        for section in self.sections:
            name, kind, flags, start, offset, size = section[:6]
            if kind == 8 or not flags & 2 or not start <= address < start + size:
                continue
            at = offset + address - start
            stop = self.blob.find(b"\0", at, offset + size)
            if stop < 0:
                raise ValueError(f"No terminated format at {address:#x}")
            name_stop = self.names.index(b"\0", name)
            return self.blob[at:stop].decode("utf-8"), self.names[name:name_stop].decode()
        raise ValueError(f"Format address {address:#x} is outside allocated file-backed ELF sections")


def decode(elf_path, capture):
    elf = ElfStrings(elf_path)
    if len(capture) < 80:
        raise ValueError("Missing 80-byte target ABI witness")
    endian = "<" if capture[:4] == b"NNT1" else ">" if capture[:4] == b"1TNN" else None
    if endian is None or endian != elf.endian:
        raise ValueError("ABI witness magic or target ELF endianness mismatch")
    layout = dict(zip(LAYOUT_KEYS, struct.unpack_from(endian + "20I", capture)))
    assert layout["header_bytes"] == 80
    assert layout["pointer_bytes"] == elf.bits // 8
    assert layout["int_bytes"] == 4 and layout["double_bytes"] == 8
    assert layout["long_long_bytes"] == 8
    order = "little" if endian == "<" else "big"

    def uint(blob, offset, size):
        assert offset + size <= len(blob)
        return int.from_bytes(blob[offset:offset + size], order)

    records = []
    cursor = layout["header_bytes"]
    while cursor < len(capture):
        length = capture[cursor]
        assert length >= layout["record_base_bytes"], f"Invalid note length {length} at {cursor}"
        record = capture[cursor:cursor + length]
        assert len(record) == length, "Truncated note"
        assert record[1] == layout["printf_note_type"], f"Unexpected note type {record[1]}"
        tag = uint(record, layout["tag_offset"], 4)
        type_word = uint(record, layout["type_offset"], 4)
        assert tag == layout["info_tag"] and type_word == 0
        fmt_address = uint(record, layout["format_offset"], layout["pointer_bytes"])
        fmt, section = elf.at(fmt_address)
        assert fmt in FORMATS, f"Unexpected format: {fmt!r}"
        # sizeof(struct)-1 includes native trailing padding. Decode only the
        # argument extent; those trailing bytes are not application arguments.
        body_bytes = length - layout["record_base_bytes"]
        body = record[layout["data_offset"]:layout["data_offset"] + body_bytes]
        values = {}
        if fmt == FORMATS[0]:
            assert not body
            message = MESSAGES[0]
        elif fmt == FORMATS[1]:
            seq, sat, rssi, uptime = struct.unpack(endian + "IIiQ", body)
            assert (seq, sat, rssi, uptime) == (42, 12, -73, 10000000001)
            values = dict(seq=seq, sat=sat, rssi=rssi, uptime=uptime)
            message = f"seq={seq} sat={sat} rssi={rssi} uptime={uptime}"
        elif fmt == FORMATS[2]:
            lat, hdop = struct.unpack(endian + "dd", body)
            expected_hdop = struct.unpack("<f", struct.pack("<f", 0.85))[0]
            assert lat == 43.6426 and hdop == expected_hdop
            values = dict(lat=lat, hdop_from_f32=hdop)
            message = f"lat={lat:.6g} hdop={hdop:.2g}"
        elif fmt == FORMATS[3]:
            attempts = uint(body, 0, 4)
            assert attempts == 3 and body[4:] == b"true\0"
            values = dict(attempts=attempts, registered=True)
            message = f"state=Online {{ attempts: {attempts}, registered: true }}"
        else:
            assert body == b"net-ready\0"
            values = dict(tag=body[:-1].decode())
            message = "tag=" + values["tag"]
        records.append(dict(
            bytes=length, argument_bytes=body_bytes, format=fmt,
            format_address=hex(fmt_address), format_section=section,
            format_in_allocated_section=True,
            ip=hex(uint(record, layout["ip_offset"], layout["pointer_bytes"])),
            task_priority=record[2], cpu=record[3],
            pid=uint(record, layout["pid_offset"], layout["pid_bytes"]),
            time=uint(record, layout["time_offset"], layout["clock_bytes"]),
            tag=tag, type_word=type_word, values=values, message=message,
            sha256=hashlib.sha256(record).hexdigest(),
        ))
        cursor += length
    assert len(records) in (0, 2, 5), f"Expected empty/scalar/rich, saw {len(records)} records"
    assert [r["format"] for r in records] == list(FORMATS[:len(records)])
    assert [r["message"] for r in records] == list(MESSAGES[:len(records)])
    return dict(
        scope="Native-note capture decoded from its ABI witness and matching ELF; execution provenance supplied by caller",
        elf=str(elf_path), elf_sha256=hashlib.sha256(elf.blob).hexdigest(),
        capture_sha256=hashlib.sha256(capture).hexdigest(),
        elf_bits=elf.bits, byteorder=order, layout=layout,
        fixture_abi_witness_bytes=layout["header_bytes"],
        native_note_bytes=len(capture) - layout["header_bytes"],
        record_count=len(records), records=records,
        semantic_messages=[r["message"] for r in records],
        all_expected_results_observed=True,
    )


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--elf", type=Path, required=True)
    source = parser.add_mutually_exclusive_group(required=True)
    source.add_argument("--capture", type=Path, help="Raw bytes, including the fixture ABI witness")
    source.add_argument("--serial", type=Path, help="Console log with NXRS_LOGGING_HEX capture")
    parser.add_argument("--out", type=Path, help="Optional JSON destination; also printed")
    args = parser.parse_args()
    if args.capture:
        capture = args.capture.read_bytes()
    else:
        matches = re.findall(rb"NXRS_LOGGING_HEX\s+([0-9a-fA-F]+)", args.serial.read_bytes())
        if len(matches) != 1:
            raise ValueError(f"Expected exactly one serial hex capture; found {len(matches)}")
        capture = bytes.fromhex(matches[0].decode())
    result = decode(args.elf, capture)
    rendered = json.dumps(result, indent=2) + "\n"
    if args.out:
        args.out.parent.mkdir(parents=True, exist_ok=True)
        args.out.write_text(rendered)
    print(rendered, end="")


if __name__ == "__main__":
    main()
