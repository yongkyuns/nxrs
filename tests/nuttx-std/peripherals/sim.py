#!/usr/bin/env python3
"""Run the existing peripheral qualification command in NuttX SIM."""
import argparse
from pathlib import Path
import sys
import tempfile

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE.parent))
from sim_console import command, console
sys.path.insert(0, str(HERE.parent.parent))
from rtos_harness.nuttx import build_firmware


def main(image):
    with tempfile.TemporaryDirectory(prefix="nxrs-peripherals-") as directory:
        with console(image, directory) as process:
            cases = [
                (b"", (b"RTC PASS", b"PERIPHERAL_WATCHDOG start=5000",
                        b"PERIPHERAL_WATCHDOG feed", b"PERIPHERAL_WATCHDOG stop",
                        b"WATCHDOG PASS", b"FLASH PASS")),
                (b" mapped-flash", (b"MAPPED FLASH PASS",)),
                (b" gpio-readback /dev/gpio1", (b"GPIO READBACK PASS levels=128 opens=4",)),
                (b" gpio-irq /dev/gpio4 /dev/gpio5", (b"GPIO IRQ PASS edges=4 opens=2",)),
                (b" io /dev/gpio1 /dev/pwm0",
                 (b"PERIPHERAL_PWM duty=32768", b"PERIPHERAL_PWM duty=16384", b"GPIO PWM CONTROL PASS")),
                (b" adc-scan-values /dev/adc0 0 1", (b"ADC SCAN PASS triggers=192 complete_scans=96 opens=3",)),
            ]
            used = []
            for _ in range(2):
                for args, markers in cases:
                    reply = command(process, b"peripheral_qualification" + args)
                    for marker in markers:
                        assert reply.splitlines().count(marker) == 1, reply
                    assert b"panicked" not in reply, reply
                    assert b"NXRS_STATUS_0" in command(process, b"echo NXRS_STATUS_$?").splitlines()
                row, = (line.split() for line in command(process, b"free").splitlines()
                        if line.rstrip().endswith(b"Umem"))
                used.append(int(row[1]))
            assert used[0] == used[1], f"retained heap grew across warm runs: {used}"
    print("PASS native peripheral operations and repeat opens")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("image", nargs="?", type=Path)
    parser.add_argument("--build-dir", type=Path)
    args = parser.parse_args()
    if args.build_dir:
        build_firmware(args.build_dir, "--manifest-path", str(HERE / "Cargo.toml"),
                       "--target", "nuttx_sim_peripherals", helpers=[HERE / "sim_init.c"])
        args.image = args.build_dir / "nuttx/nuttx"
    if args.image is None:
        parser.error("provide an image or --build-dir")
    main(args.image)
