"""Exercise the native Nordic tickless scheduler and WFI in Renode."""
import argparse
import sys
from pathlib import Path
import re

from prepare import prepare

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE.parent.parent))
from rtos_harness.nuttx import build_firmware
from run import run, shell


def qualify(renode, image, out, platform=None, models=()):
    commands = [
        'sysbus.cpu AddHookAtWfiStateChange "print(\'NXRS_WFI %s %s\' % (isInWfi, machine.ElapsedVirtualTime.TimeElapsed.TotalMilliseconds))"',
        'sysbus.cpu AddSymbolHook "rtc_handler" "print(\'NXRS_RTC %s\' % machine.ElapsedVirtualTime.TimeElapsed.TotalMilliseconds)"',
        'emulation RunFor "0.5"',
        *shell("std_demo"),
        'emulation RunFor "1"',
        *shell("sleep 10; echo RTC_SHORT_WAKE"),
        'emulation RunFor "10.2"',
        *shell("sleep 1032; echo RTC_WRAP_WAKE"),
        'emulation RunFor "1032.2"',
    ]
    uart, monitor = run(
        renode, image, platform or Path(__file__).with_name("nrf52840-dk.repl"),
        out, commands, timeout=120, models=models,
    )
    assert "STD_DEMO PASS cases=9" in uart, uart[-1500:]
    assert re.search(r"^RTC_SHORT_WAKE$", uart, re.M), uart[-800:]
    assert re.search(r"^RTC_WRAP_WAKE$", uart, re.M), uart[-800:]
    wfi = [
        (state == "True", float(ms))
        for state, ms in re.findall(r"NXRS_WFI (True|False) ([0-9.]+)", monitor)
    ]
    idle = [
        (start, end)
        for (entered, start), (exited, end) in zip(wfi, wfi[1:])
        if entered and not exited
    ]
    irq = [float(ms) for ms in re.findall(r"NXRS_RTC ([0-9.]+)", monitor)]
    wakes = [end - start for start, end in idle]
    print(f"RTC0 interrupts: {len(irq)}; longest WFI intervals (ms): {sorted(wakes)[-5:]}")
    assert any(9900 <= duration <= 10100 for duration in wakes), wakes[-10:]
    # A 24-bit LFCLK wraps every 512 s. The overflow can split the long idle.
    first, = [(start, end) for start, end in idle if abs(end - 512_000) < 1]
    assert first[1] - first[0] >= 490_000, first
    for wrap in (512_000, 1_024_000):
        assert any(abs(ms - wrap) < 1 for ms in irq), irq
        assert any(abs(end - wrap) < 1 for start, end in idle), idle[-10:]
    # The interrupt after two wraps completes the same 1032-second sleep.
    assert any(abs(ms - first[0] - 1_032_000) < 2 for ms in irq), irq
    print("PASS Nordic tickless scheduler, wrap and WFI wake")


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("--renode", default="renode")
    image = parser.add_mutually_exclusive_group(required=True)
    image.add_argument("--image", type=Path)
    image.add_argument("--build-dir", type=Path, help="Build the firmware before running")
    parser.add_argument("--out", required=True, type=Path)
    parser.add_argument("--rtc-source", type=Path,
                        help="pinned Renode source for the RTC model correction")
    parser.add_argument("--platforms", type=Path,
                        help="installed Renode platforms directory")
    args = parser.parse_args()
    if args.build_dir is not None:
        build_firmware(args.build_dir, "--app", "std-demo", "--profile", "nrf52840-dk-rtc")
        args.image = args.build_dir / "nuttx/nuttx"
    if bool(args.rtc_source) != bool(args.platforms):
        parser.error("--rtc-source and --platforms must be supplied together")
    if args.rtc_source:
        platform, models = prepare({"rtc": args.rtc_source}, args.platforms, args.out / "model")
        qualify(args.renode, args.image, args.out / "run", platform, models)
    else:
        qualify(args.renode, args.image, args.out)
