#!/usr/bin/env python3
"""Qualify the watch runtime on native NuttX SIM twice without a reboot."""

import argparse
from pathlib import Path
import sys
import tempfile

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
from sim_console import command, console


def main(image, activity, optical):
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
    args = parser.parse_args()
    main(args.image, args.activity, args.optical)
