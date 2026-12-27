"""Run the existing native ordered audio and DMA ownership qualification."""
import argparse
from pathlib import Path
import struct

from prepare import prepare
from run import monitor_path, run, shell


def qualify(renode, image, platforms, out, sources):
    platform, models = prepare(sources, platforms, out / "model")
    pcm = out / "input.pcm"
    # Independent 16 kHz signed PCM ramp with unique adjacent blocks.
    pcm.write_bytes(b"".join(struct.pack("<h", (i * 251) % 65536 - 32768)
                             for i in range(16_000 * 12)))
    commands = [
        f"sysbus.pdm SetInputFile {monitor_path(pcm)}",
        'emulation RunFor "0.5"',
        *shell("audio_capture --pdm-qualification --verify-fixture"),
        'emulation RunFor "9"',
        *shell("echo audio-test:$?"),
        'emulation RunFor "0.1"',
    ]
    uart, _ = run(renode, image, platform, out / "run", commands, models=models)
    for marker in (
        "session 1 returned four full blocks and stopped",
        "session 2 returned four full blocks and stopped",
        "ordered blocks verified, rejection retained, reopened",
        "starvation reported, native capture reopened",
        "audio-test:0",
    ):
        assert marker in uart, uart[-2000:]
    print(uart)


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("--renode", default="renode")
    parser.add_argument("--image", required=True, type=Path)
    parser.add_argument("--out", required=True, type=Path)
    parser.add_argument("--platforms", required=True, type=Path)
    parser.add_argument("--rtc-source", required=True, type=Path)
    parser.add_argument("--pdm-source", type=Path,
                        help="pinned PDM model source; omit to reproduce stock behavior")
    args = parser.parse_args()
    sources = {"rtc": args.rtc_source}
    if args.pdm_source:
        sources["pdm"] = args.pdm_source
    qualify(args.renode, args.image, args.platforms, args.out, sources)
