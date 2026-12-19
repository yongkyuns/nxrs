#!/usr/bin/env python3
"""Boot one exact ESP32-S3 image, invoke fixture, and save raw RAMLOG bytes."""
import argparse
import importlib.util
import json
from pathlib import Path
import re

ROOT = Path(__file__).resolve().parents[3]
spec = importlib.util.spec_from_file_location("nuttx_runner", ROOT / "tests/nuttx-std/run.py")
runner = importlib.util.module_from_spec(spec)
spec.loader.exec_module(runner)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--build", type=Path, required=True)
    parser.add_argument("--case", required=True)
    parser.add_argument("--output", type=Path, required=True)
    args = parser.parse_args()
    args.output.mkdir(parents=True, exist_ok=True)

    def verify(text, status, mode):
        lines = text.replace("\r", "").splitlines()
        assert lines.count("NXRS_LOGGING_BEGIN") == 1, "fixture did not start exactly once"
        assert lines.count("NXRS_LOGGING_DONE") == 1, "fixture did not finish exactly once"
        assert not any(x in text for x in ("PANIC", "panic:", "panicked at", "Assertion failed"))
        encoded = [x.removeprefix("NXRS_LOGGING_HEX ") for x in lines if x.startswith("NXRS_LOGGING_HEX ")]
        assert len(encoded) == 1, "missing or duplicate RAMLOG capture"
        raw = bytes.fromhex(encoded[0])
        if mode == "none":
            assert raw == b"", "empty control emitted logging bytes"
        if mode.startswith("text-"):
            expected = [
                "[INFO logging-study] link online",
                "[INFO logging-study] seq=42 sat=12 rssi=-73 uptime=10000000001",
            ]
            if mode == "text-rich":
                expected += [
                    "[INFO logging-study] lat=43.6426 hdop=0.85",
                    "[INFO logging-study] state=Online { attempts: 3, registered: true }",
                    "[INFO logging-study] tag=net-ready",
                ]
            assert raw == ("\n".join(expected) + "\n").encode(), repr(raw)
        assert re.findall(r"^NXRS_STATUS_([0-9]+)\s*$", status.replace("\r", ""), re.M) == ["0"]
        (args.output / "capture.bin").write_bytes(raw)
        (args.output / "capture.json").write_text(json.dumps({"case": mode, "bytes": len(raw), "hex": raw.hex()}, indent=2) + "\n")

    runner.run_cases(args.build / "nuttx/nuttx", args.output,
                     [(args.case, "logging_study")], verify,
                     esp32_image=args.build / "nuttx/nuttx.merged.bin")


if __name__ == "__main__":
    main()
