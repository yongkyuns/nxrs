#!/usr/bin/env python3
"""Run the real host encoder/decoder and preserve independently checked outputs."""
import argparse
from collections import Counter
import hashlib
import json
from pathlib import Path
import shutil
import struct
import subprocess

SCALAR = ["link online", "seq=42 sat=12 rssi=-73 uptime=10000000001"]
RICH = SCALAR + [
    "lat=43.6426 hdop=0.85",
    "state=Online { attempts: 3, registered: true }",
    "tag=net-ready",
]


def elf_metadata(path):
    """Inspect ELF64 little-endian host program headers; no guessed wire codec."""
    data = path.read_bytes()
    assert data[:6] == b"\x7fELF\x02\x01", "expected ELF64 little-endian host binary"
    header = struct.unpack_from("<16sHHIQQQIHHHHHH", data)
    phoff, shoff = header[5:7]
    phsize, phnum, shsize, shnum, names_index = header[9:14]
    sections = [struct.unpack_from("<IIQQQQIIQQ", data, shoff + i * shsize)
                for i in range(shnum)]
    names = sections[names_index]
    names = data[names[4]:names[4] + names[5]]
    def name(section):
        return names[section[0]:].split(b"\0", 1)[0].decode()
    section = next(s for s in sections if name(s) == ".defmt")
    assert section[2] & 2 == 0, "dictionary section is allocated"
    loads = []
    for i in range(phnum):
        segment = struct.unpack_from("<IIQQQQQQ", data, phoff + i * phsize)
        if segment[0] == 1:
            loads.append(data[segment[2]:segment[2] + segment[5]])
    needles = [b"link online", b"seq={=u32}", b"lat={=f64}", b"state={=?}", b"tag={=str}"]
    for needle in needles:
        assert needle in data, f"missing dictionary string: {needle!r}"
        assert not any(needle in load for load in loads), f"format string in PT_LOAD: {needle!r}"
    assert any(b"net-ready" in load for load in loads), "dynamic-string positive control missing"
    return {"section": ".defmt", "section_bytes": section[5], "allocated": False,
            "static_formats_in_load_segments": False, "dynamic_string_in_load_segments": True,
            "producer_sha256": hashlib.sha256(data).hexdigest()}


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--binaries", required=True, type=Path)
    parser.add_argument("--out", required=True, type=Path)
    args = parser.parse_args()
    args.out.mkdir(parents=True, exist_ok=True)
    producer = args.binaries / "logging-defmt-host"
    decoder = args.binaries / "logging-defmt-decode"
    report = {"scope": "Linux host encoder/decoder; no NuttX scheduler, ISR, hardware, or firmware footprint claim",
              "defmt": "1.2.0", "decoder": "1.2.0", "encoding": "rzcobs", "DEFMT_LOG": "trace",
              "metadata": elf_metadata(producer), "cases": {}}
    for case, expected, dropped in (
        ("scalar", SCALAR, 0), ("rich", RICH, 0),
        ("oversize", SCALAR, 1), ("full", SCALAR, 2),
        ("concurrent", RICH * 64, 0),
    ):
        produced = subprocess.run([producer, case], capture_output=True, check=True)
        capture = args.out / f"{case}.bin"
        capture.write_bytes(produced.stdout)
        (args.out / f"{case}.producer.json").write_bytes(produced.stderr)
        actual = json.loads(produced.stderr)
        assert actual["records"] == len(expected)
        assert actual["dropped"] == dropped
        if case != "concurrent":
            assert actual["allocation_scope"] == "record-production"
            assert actual["allocation_calls"] == 0
        decoded = subprocess.run([decoder, producer, capture], capture_output=True, check=True)
        (args.out / f"{case}.txt").write_bytes(decoded.stdout)
        (args.out / f"{case}.decoder.json").write_bytes(decoded.stderr)
        lines = decoded.stdout.decode().splitlines()
        assert Counter(lines) == Counter(expected)
        if case != "concurrent":
            assert lines == expected
        assert json.loads(decoded.stderr) == {"decoded": len(expected), "malformed": 0}
        report["cases"][case] = actual

    # Replace one complete frame with invalid rzCOBS, then require later records.
    parts = (args.out / "rich.bin").read_bytes().split(b"\0")
    assert parts[0] == parts[-1] == b"" and len(parts) == 7
    parts[2] = b"\xff"
    damaged = args.out / "damaged.bin"
    damaged.write_bytes(b"\0".join(parts))
    decoded = subprocess.run([decoder, producer, damaged], capture_output=True, check=True)
    assert decoded.stdout.decode().splitlines() == RICH[:1] + RICH[2:]
    assert json.loads(decoded.stderr) == {"decoded": 4, "malformed": 1}
    (args.out / "damaged.txt").write_bytes(decoded.stdout)
    (args.out / "damaged.decoder.json").write_bytes(decoded.stderr)
    report["cases"]["damaged"] = json.loads(decoded.stderr)

    # An ELF with no dictionary is rejected. A wrong *valid* dictionary is not
    # inherently detected by defmt: production envelopes must bind firmware ID.
    wrong = subprocess.run([decoder, decoder, args.out / "rich.bin"], capture_output=True)
    assert wrong.returncode != 0 and b"no defmt dictionary" in wrong.stderr
    (args.out / "missing-dictionary.stderr").write_bytes(wrong.stderr)
    report["missing_dictionary_rejected"] = True
    report["wrong_valid_dictionary_detection"] = "Requires external exact-firmware identity binding"
    for binary in (producer, decoder):
        shutil.copyfile(binary, args.out / binary.name)
    report["decoder_sha256"] = hashlib.sha256(decoder.read_bytes()).hexdigest()
    for flag, label in (("-SW", "sections"), ("-lW", "segments"), ("-sW", "symbols")):
        output = subprocess.run(["readelf", flag, producer], check=True, capture_output=True).stdout
        (args.out / f"producer-{label}.txt").write_bytes(output)
    (args.out / "summary.json").write_text(json.dumps(report, indent=2) + "\n")
    print(json.dumps(report, indent=2))


if __name__ == "__main__":
    main()
