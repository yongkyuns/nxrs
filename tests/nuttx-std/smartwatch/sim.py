#!/usr/bin/env python3
"""Qualify the watch runtime on native NuttX SIM twice without a reboot."""

import argparse
from pathlib import Path
import sys
import tempfile

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE.parent.parent))
from rtos_harness.nuttx import build_firmware

sys.path.insert(0, str(HERE.parent))
from sim_console import command, console
from history_checks import verify_history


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
    # The native optical model timestamps GPIO edges against guest time. Slow
    # the guest clock so host scheduling jitter does not fabricate late sensor
    # interrupts. The device cadence and all guest timing checks remain intact.
    arguments = ("--sim-rt-ratio=25",) if optical else ()
    with tempfile.TemporaryDirectory(prefix="nxrs-smartwatch-") as directory:
        with console(image, directory, *arguments) as process:
            for _ in range(2):
                output = command(process, b"smartwatch_qualification", timeout=60 if optical else 10)
                assert marker in output
                assert b"watch-test:0\n" in command(process, b"echo watch-test:$?")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("image", type=Path, nargs="?")
    parser.add_argument("--build-dir", type=Path, help="Build the watch qualification before running")
    variant = parser.add_mutually_exclusive_group()
    variant.add_argument("--activity", action="store_true")
    variant.add_argument("--optical", action="store_true")
    variant.add_argument("--history", action="store_true")
    args = parser.parse_args()
    if (args.image is None) == (args.build_dir is None):
        parser.error("choose an existing image or --build-dir")
    if args.build_dir is not None:
        fixture = HERE.parent
        helpers = [fixture / "display/lcddev_lab.c", HERE / "touch_input.c"]
        selection = ["--manifest-path", str(HERE / "Cargo.toml"), "--profile", "nuttx-sim-smartwatch"]
        case = "history" if args.history else "optical" if args.optical else "activity" if args.activity else None
        if case:
            selection[-1] += f"-{case}"
            selection.extend(["--bin", case])
            helpers.append(HERE / f"{case}_init.c")
            if args.history:
                helpers.append(fixture / "recording/recording_fixture.c")
            helpers.append(fixture / "tracker-sim/devices.c")
        if args.optical or args.history:
            helpers.append(fixture / "ppg/sim_init.c")
        if args.history:
            helpers.append(fixture / "temperature/sim_init.c")
        build_firmware(args.build_dir, *selection, helpers=helpers)
        args.image = args.build_dir / "nuttx/nuttx"
    main(args.image, args.activity, args.optical, args.history)
