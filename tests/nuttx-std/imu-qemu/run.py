#!/usr/bin/env python3
"""Exercise the real NuttX IMU provider against emulated IMUs."""
import argparse
from pathlib import Path
import sys

from checks import BUSES, SENSORS, verify, verify_selection

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
from run import run_cases

if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("output", type=Path)
    parser.add_argument("--sensor", choices=SENSORS, default="bmi270",
                        help="Expected generated sensor binding")
    parser.add_argument("--bus", choices=BUSES, default="i2c",
                        help="Expected generated bus binding")
    args = parser.parse_args()
    kernel = args.output / "nuttx/nuttx"
    flash = kernel.with_name("nuttx.merged.bin")
    if not kernel.is_file() or not flash.is_file():
        parser.error("output must contain the built kernel and merged flash image")
    verify_selection(args.output, args.sensor, args.bus)
    run_cases(kernel, args.output, [(args.bus, "imu_qemu")],
              lambda text, status, bus: verify(text, status, args.sensor, bus),
              esp32_image=flash)
