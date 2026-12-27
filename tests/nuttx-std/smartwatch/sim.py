#!/usr/bin/env python3
"""Qualify the watch runtime on native NuttX SIM twice without a reboot."""

import argparse
from pathlib import Path
import struct
import sys
import zlib
import tempfile

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
from sim_console import command, console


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


def main(image, activity, optical, history):
    if history:
        with tempfile.TemporaryDirectory(prefix="nxrs-watch-history-") as directory:
            with console(image, directory) as process:
                command(process, b"free")
                baseline = command(process, b"ps")
                assert b"watch-history" not in baseline
                for count, mode in enumerate((b"first", b"second"), start=1):
                    output = command(process, b"smartwatch_qualification " + mode, timeout=80)
                    assert b"SMARTWATCH SUMMARY PASS " + mode in output
                    assert b"watch-test:0\n" in command(process, b"echo watch-test:$?")
                    command(process, b"free")
                    tasks = command(process, b"ps")
                    assert b"watch-history" not in tasks
                    command(process, b"dd if=/dev/watch-records of=/watch-fixture/records.bin bs=4096 count=2")
                    assert b"flash-read:0\n" in command(process, b"echo flash-read:$?")
                    verify_history(Path(directory) / "records.bin", count)
                output = command(process, b"smartwatch_qualification full", timeout=15)
                assert b"SMARTWATCH HISTORY FULL PASS" in output
                assert b"watch-test:0\n" in command(process, b"echo watch-test:$?")
                command(process, b"free")
                tasks = command(process, b"ps")
                assert b"watch-history" not in tasks
        return
    if optical:
        marker = b"SMARTWATCH OPTICAL PASS native pulse, motion invalidation and joined retirement"
    elif activity:
        marker = b"SMARTWATCH ACTIVITY PASS native BMI270 steps, fault and touch retirement"
    else:
        marker = b"SMARTWATCH PASS native LCDDEV pixels, UINPUT tabs and joined touch retirement"
    with tempfile.TemporaryDirectory(prefix="nxrs-smartwatch-") as directory:
        with console(image, directory) as process:
            for _ in range(2):
                output = command(process, b"smartwatch_qualification", timeout=15 if optical else 10)
                assert marker in output
                assert b"watch-test:0\n" in command(process, b"echo watch-test:$?")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("image", type=Path)
    variant = parser.add_mutually_exclusive_group()
    variant.add_argument("--activity", action="store_true")
    variant.add_argument("--optical", action="store_true")
    variant.add_argument("--history", action="store_true")
    args = parser.parse_args()
    main(args.image, args.activity, args.optical, args.history)
