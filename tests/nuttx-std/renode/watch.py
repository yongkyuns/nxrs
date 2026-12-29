"""Ordinary smartwatch on native TWIM and modeled panel, touch and NOR."""
import argparse
from pathlib import Path
import re
import struct
import sys

from prepare import prepare
from run import monitor_path, run, shell

sys.path.insert(0, str(Path(__file__).resolve().parents[2]))
from rtos_harness.nuttx import build_firmware

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "smartwatch"))
from history_checks import verify_history

SETTINGS = 16 * 1024
RECORDS = 8 * 1024
PANEL_BYTES = 240 * 240 * 2


def pixel(frame, x, y):
    return struct.unpack_from("<H", frame, 2 * (y * 240 + x))[0]


def boot(args, platform, models, backing, out):
    retained = out.parent / f"{out.name}-retained.bin"
    home = out.parent / f"{out.name}-home.bin"
    activity = out.parent / f"{out.name}-activity.bin"
    commands = [
        f"machine LoadPlatformDescription {monitor_path(Path(__file__).with_name('watch-devices.repl'))}",
        f"sysbus LoadBinary {monitor_path(backing)} 0x60000000",
        "sysbus.twi0.skin Temperature 36.25",
        'sysbus.cpu AddHookAtWfiStateChange "print(\'WATCH_WFI %s %s\' % (isInWfi, machine.ElapsedVirtualTime.TimeElapsed.TotalMilliseconds))"',
        'emulation RunFor "2"',
        f'dump_file 0x60020000 {PANEL_BYTES} "{home.resolve().as_posix()}"',
        *shell("dd if=/watch-input/down of=/dev/utouch bs=512 count=1"),
        *shell("dd if=/watch-input/up of=/dev/utouch bs=512 count=1"),
        'emulation RunFor "0.2"',
        f'dump_file 0x60020000 {PANEL_BYTES} "{activity.resolve().as_posix()}"',
        'emulation RunFor "60"',
        *shell("ps"),
        'emulation RunFor "0.1"',
        f'dump_file 0x60000000 {SETTINGS + RECORDS} "{retained.resolve().as_posix()}"',
    ]
    uart, monitor = run(args.renode, args.image, platform, out, commands, timeout=90, models=models)
    print(uart)
    assert "Assertion failed" not in uart and "smartwatch display:" not in uart, uart[-1000:]
    tasks = re.findall(r"^\s*\d+.*\d+\.\d+%!?\s+(\S+)", uart, re.M)
    assert {"smartwatch", "touch", "watch-history"} <= set(tasks), uart[-1500:]
    assert uart.count("32 bytes (1 blocks) copied") == 2, uart[-1500:]
    home_pixels = home.read_bytes()
    activity_pixels = activity.read_bytes()
    assert len(home_pixels) == len(activity_pixels) == PANEL_BYTES
    # The independent panel coordinates are shared with the native watch UI tests.
    assert pixel(home_pixels, 70, 201) == 0x4f5a
    assert pixel(activity_pixels, 120, 201) == 0x4f5a
    assert pixel(activity_pixels, 70, 201) != 0x4f5a
    # Independent temperature label glyph pixels from the native watch test.
    for x, y, expected in ((121, 77, 0xffff), (126, 73, 0xffff), (137, 73, 0xffff), (139, 77, 0x2945)):
        assert pixel(activity_pixels, x, y) == expected
    transitions = [(state == "True", float(ms)) for state, ms in re.findall(r"WATCH_WFI (True|False) ([0-9.]+)", monitor)]
    idle = [end - start for (entered, start), (exited, end) in zip(transitions, transitions[1:]) if entered and not exited]
    assert max(idle) >= 100, idle[-10:]
    for filled in re.findall(r"(\d+\.\d+)%", uart):
        assert float(filled) < 85, uart[-1500:]
    return retained


def qualify(args):
    platform, models = prepare({"rtc": args.rtc_source,
                                "twim": Path(__file__).with_name("models") / "NRF52840_TWIM.cs",
                                "max30208": args.temperature_source}, args.platforms, args.out / "model")
    backing = args.out / "erased.bin"
    backing.write_bytes(bytes([255]) * (SETTINGS + RECORDS))
    previous = None
    previous_settings = None
    for cycle in range(1, 3):
        backing = boot(args, platform, models, backing, args.out / f"boot-{cycle}")
        records = args.out / f"records-{cycle}.bin"
        raw = backing.read_bytes()
        records.write_bytes(raw[SETTINGS:])
        verify_history(records, cycle, temperature_only=True)
        current = records.read_bytes()
        if previous is not None:
            assert previous[:4096] == current[:4096]
            assert previous_settings == raw[:SETTINGS]
        previous = current
        previous_settings = raw[:SETTINGS]
    print("PASS ordinary smartwatch display/touch, native temperature, WFI and retained history")


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("--renode", default="renode")
    image = parser.add_mutually_exclusive_group(required=True)
    image.add_argument("--image", type=Path)
    image.add_argument("--build-dir", type=Path, help="Build the ordinary firmware before running")
    parser.add_argument("--out", required=True, type=Path)
    parser.add_argument("--platforms", required=True, type=Path)
    parser.add_argument("--rtc-source", required=True, type=Path)
    parser.add_argument("--temperature-source", required=True, type=Path)
    args = parser.parse_args()
    if args.build_dir is not None:
        fixture = Path(__file__).resolve().parent.parent
        build_firmware(args.build_dir, "--app", "smartwatch", "--profile", "nrf52840-dk-watch-renode",
                       helpers=(fixture / "display/lcddev_lab.c", fixture / "smartwatch/touch_input.c",
                                fixture / "smartwatch/renode_init.c", fixture / "recording/recording_fixture.c"))
        args.image = args.build_dir / "nuttx/nuttx"
    qualify(args)
