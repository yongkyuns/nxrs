"""Ordinary voice firmware on native PDM, button, LED and modeled raw NOR."""
import argparse
from pathlib import Path
import re
import sys

from prepare import prepare
from run import monitor_path, read_wfi, run, sample_to_file, shell, wfi_trace

sys.path.insert(0, str(Path(__file__).resolve().parents[2]))
from rtos_harness.nuttx import build_firmware

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "voice"))
from recording_checks import sample_pcm, verify_records

SETTINGS = 16 * 1024
RECORDS = 64 * 1024


def boot(args, platform, models, pcm, backing, out):
    retained = out.parent / f"{out.name}-retained.bin"
    led_states = out / "led-states.txt"
    wfi_states = out / "wfi-states.txt"
    # The monitor and asynchronous simulator logs share stdout. Sample the
    # actual LED model into a file so a log line cannot split its result.
    led_sample = sample_to_file(led_states, "monitor.Machine['sysbus.gpio0.led0'].State")
    commands = [
        f"machine LoadPlatformDescription {monitor_path(Path(__file__).with_name('voice-devices.repl'))}",
        f"sysbus LoadBinary {monitor_path(backing)} 0x60000000",
        f"sysbus.pdm SetInputFile {monitor_path(pcm)}",
        "sysbus.twi0.pmic EnqueueResponseByte 0",
        *["sysbus.twi0.pmic EnqueueResponseByte 1"] * 12,
        "logLevel -1 sysbus.twi0.pmic",
        wfi_trace(wfi_states),
        'emulation RunFor "1"',
        *shell("ps"),
        'emulation RunFor "0.1"',
        f'python "{led_sample}"',
        "sysbus.gpio0.sw0 Press",
        'emulation RunFor "0.6"',
        f'python "{led_sample}"',
        "sysbus.gpio0.sw0 Release",
        'emulation RunFor "0.3"',
        "sysbus.gpio0.sw0 Press",
        'emulation RunFor "1.5"',
        f'python "{led_sample}"',
        *shell("ps"),
        "sysbus.gpio0.sw0 Release",
        'emulation RunFor "0.6"',
        f'python "{led_sample}"',
        *shell("ps"),
        'emulation RunFor "0.1"',
        f'dump_file 0x60000000 {SETTINGS + RECORDS} "{retained.resolve().as_posix()}"',
    ]
    uart, monitor = run(args.renode, args.image, platform, out, commands, models=models)
    print(uart)
    assert "voice assistant unavailable: Unavailable" in uart, uart[-1000:]
    assert "Assertion failed" not in uart and "voice wearable:" not in uart, uart[-1000:]
    states = led_states.read_text().splitlines()
    assert states == ["False", "False", "True", "False"], states
    assert monitor.count("Received 2 bytes: [0x2, 0x7]") >= 3, monitor[-1500:]
    # The microphone worker exists only during the successful recording.
    tasks = re.findall(r"^\s*\d+.*(?:voice_wearable|microphone|voice_renode_ini|Idle_Task).*$", uart, re.M)
    snapshots = uart.split("ps\n")[1:]
    assert len(snapshots) == 3, uart
    assert all("voice_wearable" in snapshot and "button" in snapshot for snapshot in snapshots), uart
    assert ["microphone" in snapshot for snapshot in snapshots] == [False, True, False], uart
    for line in tasks:
        used = re.search(r"(\d+\.\d+)%", line)
        assert used is not None and float(used.group(1)) < 85, line
    wfi = read_wfi(wfi_states)
    idle = [end - start for (entered, start), (exited, end) in zip(wfi, wfi[1:]) if entered and not exited]
    assert max(idle) >= 250, idle[-10:]
    return retained


def qualify(args):
    platform, models = prepare({"rtc": args.rtc_source, "pdm": args.pdm_source,
                                "twim": Path(__file__).with_name("models") / "NRF52840_TWIM.cs"},
                               args.platforms, args.out / "model")
    pcm = args.out / "input.pcm"
    pcm.write_bytes(sample_pcm())
    backing = args.out / "erased.bin"
    backing.write_bytes(bytes([255]) * (SETTINGS + RECORDS))
    first = None
    previous_settings = None
    for cycle in range(1, 3):
        backing = boot(args, platform, models, pcm, backing, args.out / f"boot-{cycle}")
        records = args.out / f"records-{cycle}.bin"
        raw = backing.read_bytes()
        records.write_bytes(raw[SETTINGS:])
        clips = verify_records(records, clip_count=cycle, warmup_blocks=3)
        assert all(samples >= 320 * 40 for _, samples in clips), clips
        current = records.read_bytes()
        if first is not None:
            assert previous_settings == raw[:SETTINGS]
            # Every programmed record from the preceding boot must be intact.
            for offset in range(0, RECORDS, 4096):
                previous = first[offset:offset + 4096]
                if previous != bytes([255]) * 4096:
                    assert current[offset:offset + 4096] == previous
        first = current
        previous_settings = raw[:SETTINGS]
    print("PASS ordinary voice recording, idle wake, and committed history across two modeled boots")


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("--renode", default="renode")
    image = parser.add_mutually_exclusive_group(required=True)
    image.add_argument("--image", type=Path)
    image.add_argument("--build-dir", type=Path, help="Build the ordinary firmware before running")
    parser.add_argument("--out", required=True, type=Path)
    parser.add_argument("--platforms", required=True, type=Path)
    parser.add_argument("--rtc-source", required=True, type=Path)
    parser.add_argument("--pdm-source", required=True, type=Path)
    args = parser.parse_args()
    if args.build_dir is not None:
        fixture = Path(__file__).resolve().parent.parent
        build_firmware(args.build_dir, "--app", "voice-wearable", "--profile", "nrf52840-dk-voice-renode",
                       helpers=(fixture / "voice/renode_init.c", fixture / "recording/recording_fixture.c"))
        args.image = args.build_dir / "nuttx/nuttx"
    qualify(args)
