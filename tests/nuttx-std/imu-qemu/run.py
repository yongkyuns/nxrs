#!/usr/bin/env python3
"""Exercise the real NuttX IMU provider against emulated IMUs."""
import argparse
from pathlib import Path
import sys

from checks import BUSES, SENSORS, verify, verify_selection

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE.parent.parent))
from rtos_harness.nuttx import build_firmware

sys.path.insert(0, str(HERE.parent))
from run import run_cases

if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("output", type=Path, nargs="?", help="Existing firmware build directory")
    parser.add_argument("--build-dir", type=Path, help="Build and run in this directory")
    parser.add_argument("--sensor", choices=SENSORS, default="bmi270",
                        help="Expected generated sensor binding")
    parser.add_argument("--bus", choices=BUSES, default="i2c",
                        help="Expected generated bus binding")
    args = parser.parse_args()
    if (args.output is None) == (args.build_dir is None):
        parser.error("choose an existing output directory or --build-dir")
    if args.build_dir is not None:
        args.output = args.build_dir
        overlays = {
            ("bmi270", "i2c"): (),
            ("bmi270", "spi"): ("bmi270-spi.toml", "spi.overlay.toml"),
            ("lsm6dso", "i2c"): ("lsm6dso.toml", "lsm6dso.overlay.toml"),
            ("lsm6dso", "spi"): ("lsm6dso-spi.toml", "lsm6dso-spi.overlay.toml"),
        }[args.sensor, args.bus]
        paths = () if not overlays else (
            HERE.parent / "imu-qualification/overlays" / overlays[0],
            HERE / overlays[1],
        )
        build_firmware(args.output, "--manifest-path", str(HERE / "Cargo.toml"),
                       "--target", "esp32s3_devkit_imu_qemu",
                       helpers=(HERE / "imu_bus.c", HERE / f"{args.sensor}_lower.c"),
                       overlays=paths)
    kernel = args.output / "nuttx/nuttx"
    flash = kernel.with_name("nuttx.merged.bin")
    if not kernel.is_file() or not flash.is_file():
        parser.error("output must contain the built kernel and merged flash image")
    verify_selection(args.output, args.sensor, args.bus)
    run_cases(kernel, args.output, [(args.bus, "imu_qemu")],
              lambda text, status, bus: verify(text, status, args.sensor, bus),
              esp32_image=flash)
