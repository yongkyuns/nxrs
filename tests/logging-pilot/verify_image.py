#!/usr/bin/env python3
"""Check exact ELF payload preservation in ESP32-S3 RAM-only-header images."""
import argparse
import hashlib
import json
from pathlib import Path
import struct
import subprocess
import sys

from esptool.bin_image import ESP32S3FirmwareImage


def digest(data):
    return hashlib.sha256(data).hexdigest()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--root", type=Path, default=Path(__file__).resolve().parents[2])
    parser.add_argument("--elf", type=Path, required=True)
    parser.add_argument("--image", type=Path, required=True)
    parser.add_argument("--merged", type=Path)
    parser.add_argument("--output", type=Path, required=True)
    args = parser.parse_args()
    sys.path.insert(0, str(args.root / "tests"))
    from rtos_harness.images import parse_sections

    elf = args.elf.read_bytes()
    image = args.image.read_bytes()
    assert elf[:6] == b"\x7fELF\x01\x01", "expected 32-bit little-endian ELF"
    with args.image.open("rb") as stream:
        decoded = ESP32S3FirmwareImage(stream)
        hidden_offset = stream.tell()
    assert decoded.checksum == decoded.calculate_checksum(), "ROM checksum mismatch"
    assert not decoded.append_digest, "expected normal NuttX RAM-only header"
    records = [(s.addr, s.data, True) for s in decoded.segments]
    offset = hidden_offset
    while offset < len(image):
        assert offset + 8 <= len(image), "incomplete hidden record header"
        address, length = struct.unpack_from("<II", image, offset)
        offset += 8
        assert offset + length <= len(image), "incomplete hidden record"
        records.append((address, image[offset:offset + length], False))
        offset += length
    valid_ranges = (
        (0x3C000000, 0x3E000000), (0x3FC80000, 0x3FD00000),
        (0x40370000, 0x40400000), (0x42000000, 0x44000000),
        (0x50000000, 0x50100000), (0x600FE000, 0x60100000),
    )
    for address, data, visible in records:
        if address == 0 and not visible:
            assert data and not any(data), "nonzero hidden padding data"
        else:
            assert any(lo <= address and address + len(data) <= hi for lo, hi in valid_ranges), \
                f"invalid runtime segment {address:#x}+{len(data)}"
    readelf = subprocess.check_output(
        ["xtensa-esp32s3-elf-readelf", "-W", "-S", str(args.elf)], text=True
    )
    sections = parse_sections(readelf)
    allocated = [s for s in sections if "A" in s["flags"] and s["type"] != "NOBITS" and s["size"]]
    matches = []
    for section in allocated:
        candidates = [(address, data) for address, data, _ in records if address
                      and address <= section["address"]
                      and section["address"] + section["size"] <= address + len(data)]
        assert len(candidates) == 1, f"section mapping is not unique: {section['name']}"
        address, data = candidates[0]
        start = section["address"] - address
        expected = elf[section["offset"]:section["offset"] + section["size"]]
        assert data[start:start + section["size"]] == expected, section["name"]
        matches.append({"section": section["name"], "bytes": section["size"], "sha256": digest(expected)})
    header = struct.unpack_from("<16sHHIIIIIHHHHHH", elf)
    programs = [struct.unpack_from("<IIIIIIII", elf, header[5] + i * header[9])
                for i in range(header[10])]
    loads = [elf[p[1]:p[1] + p[4]] for p in programs if p[0] == 1 and p[4]]
    metadata = []
    for section in sections:
        if section["name"] not in (".defmt", ".nxrs_log_identity"):
            continue
        assert "A" not in section["flags"] and section["address"] == 0
        for p in programs:
            if p[0] == 1 and p[4]:
                assert max(section["offset"], p[1]) >= min(section["offset"] + section["size"], p[1] + p[4])
        metadata.append({"section": section["name"], "bytes": section["size"], "address": 0,
                         "allocated": False, "in_load_segment": False})
    formats = []
    names = subprocess.check_output(
        ["xtensa-esp32s3-elf-nm", "--defined-only", str(args.elf)], text=True
    )
    for line in names.splitlines():
        words = line.split(None, 2)
        if len(words) != 3 or not words[2].startswith('{"package":'):
            continue
        entry = json.loads(words[2])
        if entry.get("package") != "nxrs-motion-tracker" or not entry.get("tag", "").startswith("defmt_"):
            continue
        identifier = int(words[0], 16)
        assert identifier > 0, "defmt record uses reserved zero ID"
        literal = entry["data"].encode()
        formats.append({"id": identifier, "format": entry["data"],
                        "in_any_pt_load": any(literal in data for data in loads),
                        "in_image": literal in image})
    merged_verified = None
    if args.merged:
        merged = args.merged.read_bytes()
        assert merged.startswith(image) and all(b == 255 for b in merged[len(image):])
        merged_verified = {"bytes": len(merged), "sha256": digest(merged), "tail_all_ff": True}
    result = {"elf_sha256": digest(elf), "image_sha256": digest(image),
              "image_bytes": len(image), "rom_checksum": decoded.checksum,
              "rom_segment_count": len(decoded.segments), "hidden_offset": hidden_offset,
              "records": [{"address": address, "bytes": len(data), "rom_visible": visible,
                           "padding": address == 0} for address, data, visible in records],
              "file_backed_allocated_bytes_preserved": sum(s["bytes"] for s in matches),
              "sections": matches, "metadata": metadata, "application_formats": formats,
              "merged_image": merged_verified, "passed": True}
    args.output.write_text(json.dumps(result, indent=2) + "\n")
    print(json.dumps({"passed": True, "payload_bytes": result["file_backed_allocated_bytes_preserved"],
                      "metadata": metadata, "application_formats": len(formats),
                      "formats_found_in_image": sum(f["in_image"] for f in formats)}))


if __name__ == "__main__":
    main()
