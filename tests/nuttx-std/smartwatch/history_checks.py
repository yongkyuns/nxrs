"""Independent verification of committed smartwatch health records."""

import struct
import zlib


def verify_history(path, count, temperature_only=False):
    raw = path.read_bytes()
    assert len(raw) == 8192
    for index in range(count):
        sector = raw[index * 4096:(index + 1) * 4096]
        header, footer = sector[:68], sector[-256:][:36]
        assert header[:8] == b"NXRSREC1" and footer[:8] == b"NXRCMIT1"
        history, record, stream, first, stamp, sample_count, gap, length, fmt, version = (
            struct.unpack("<QQQQQIIIHH", header[8:64])
        )
        assert (history, record, stream, first, sample_count, gap, length, fmt, version) == (
            99, index + 1, index + 1, 0, 1, 0, 17, 3, 1,
        )
        assert stamp > 0
        payload = sector[68:68 + length]
        flags, utc, steps, pulse, temperature = struct.unpack("<BQIHh", payload)
        if temperature_only:
            assert flags in (0b1000, 0b1001) and steps == 0 and pulse == 0
            assert (utc > 0) == bool(flags & 1)
        else:
            assert flags == (0b1111 if index == 0 else 0b1011)
            assert utc > 0 and steps == index and pulse == (60 if index == 0 else 0)
        assert temperature == 3625
        assert footer[8:24] == header[8:24] and footer[24:28] == header[64:68]
        assert struct.unpack("<I", header[64:68])[0] == zlib.crc32(header[:64])
        assert struct.unpack("<I", footer[28:32])[0] == zlib.crc32(payload)
        assert struct.unpack("<I", footer[32:36])[0] == zlib.crc32(footer[:32])
    assert raw[count * 4096:] == bytes([255]) * ((2 - count) * 4096)
    print(f"{count} raw NOR health summaries match independent fields and CRCs.")
