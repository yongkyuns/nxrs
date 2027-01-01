#!/usr/bin/env python3
"""Run the radio allocation matrix on a NuttX ESP32-S3 QEMU kernel."""
import argparse
from pathlib import Path
import re
import sys

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
from run import run_cases


def verify(text, status, mode):
    assert text.replace("\r", "").splitlines().count("RADIO_POOL_PASS") == 1, text
    assert not any(marker in text + status for marker in
                   ("PANIC", "panic:", "panicked at", "Assertion failed")), text + status
    values = re.findall(r"^NXRS_STATUS_([0-9]+)\s*$", status.replace("\r", ""), re.M)
    assert values == ["0"], status


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("build", type=Path)
    args = parser.parse_args()
    kernel = args.build / "nuttx/nuttx"
    run_cases(kernel, args.build, [("radio-pool", "radio_pool")], verify,
              esp32_image=kernel.with_name("nuttx.merged.bin"), debug=False)
