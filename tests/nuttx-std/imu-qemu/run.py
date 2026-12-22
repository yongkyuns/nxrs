#!/usr/bin/env python3
"""Exercise the real NuttX IMU provider against the emulated BMI270."""
import argparse
import json
from pathlib import Path
import re
import sys

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
from run import run_cases


REPORT = "IMU_QEMU PASS samples=12 overflow=1 reopens=2"
BUSES = {
    "i2c": ("/dev/i2c0", "Bmi270"),
    "spi": ("/dev/spi2", "Bmi270Spi"),
}


def verify_selection(output, bus):
    selection = json.loads((output / "provider-selection.json").read_text())
    graph = selection["resolved-composition"]["graph"]
    sensor = graph["devices"][graph["aliases"]["imu"]]
    resource = graph["resources"][sensor["bus"]]
    path, implementation = BUSES[bus]
    assert (resource["kind"], resource["device"], graph["imu_implementation"]) == (
        bus, path, implementation)
    assert sensor["compatible"] == "bosch,bmi270"
    assert set(selection["driver_features"]) == {"nxrs-device/bmi270", f"nxrs-device/{bus}"}


def verify(text, status, bus):
    assert not re.search(r"panic|assertion failed", text, re.IGNORECASE), text
    path, _ = BUSES[bus]
    routes = [line for line in text.splitlines() if line.startswith("IMU_FIXTURE ")]
    assert routes == [f"IMU_FIXTURE bus={bus} path={path}"], text
    reports = [line for line in text.splitlines() if line.startswith("IMU_QEMU ")]
    assert reports == [REPORT], text
    assert re.findall(r"^NXRS_STATUS_([0-9]+)\s*$", status, re.M) == ["0"], status


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("output", type=Path)
    parser.add_argument("--bus", choices=("i2c", "spi"), default="i2c",
                        help="Expected generated bus binding")
    args = parser.parse_args()
    kernel = args.output / "nuttx/nuttx"
    flash = kernel.with_name("nuttx.merged.bin")
    if not kernel.is_file() or not flash.is_file():
        parser.error("output must contain the built kernel and merged flash image")
    verify_selection(args.output, args.bus)
    run_cases(kernel, args.output, [(args.bus, "imu_qemu")], verify, esp32_image=flash)
