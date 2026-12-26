#!/usr/bin/env python3
"""Qualify the watch runtime on native NuttX SIM twice without a reboot."""

import argparse
from pathlib import Path
import sys
import tempfile

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
from sim_console import command, console


def main(image):
    with tempfile.TemporaryDirectory(prefix="nxrs-smartwatch-") as directory:
        with console(image, directory) as process:
            for _ in range(2):
                output = command(process, b"smartwatch_qualification")
                assert b"SMARTWATCH PASS native LCDDEV pixels, UINPUT tabs and joined touch retirement" in output
                assert b"watch-test:0\n" in command(process, b"echo watch-test:$?")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("image", type=Path)
    main(parser.parse_args().image)
