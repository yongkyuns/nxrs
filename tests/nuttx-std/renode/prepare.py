"""Prepare the pinned RTC model correction without modifying Renode itself."""
import hashlib
import os
from pathlib import Path
import subprocess


# Renode 1.17.1, renode-infrastructure 137582ff0564c25f0bf3ea24870018c87a66f88c.
RTC_SOURCE_SHA256 = "e9c0780c8498f29b161a2fa64fc321bd0da470ddce2321faf3df7078b66e716a"


def prepare(source, platforms, out):
    content = source.read_bytes()
    if hashlib.sha256(content).hexdigest() != RTC_SOURCE_SHA256:
        raise ValueError("RTC model must match the pinned Renode 1.17.1 source")
    out.mkdir(parents=True)
    model = out / "NRF52840_RTC.cs"
    model.write_text(content.decode("utf-8-sig"))
    patch = Path(__file__).resolve().parents[3] / "upstream/renode/patches/0001-nrf52840-rtc-overflow.patch"
    subprocess.run(["git", "apply", "--no-index", str(patch.resolve())], cwd=out,
                   env={**os.environ, "GIT_CEILING_DIRECTORIES": str(out.resolve().parent)},
                   check=True)
    cpu = (platforms / "cpus/nrf52840.repl").read_text()
    name = "Timers.NRF52840_RTC @"
    if cpu.count(name) != 3:
        raise ValueError("Expected three RTC instances in the installed platform")
    cpu_path = out / "nrf52840.repl"
    cpu_path.write_text(cpu.replace(name, "Timers.NRF52840_RTC_Overflow @"))
    board = (platforms / "boards/nrf52840dk_nrf52840.repl").read_text()
    original = 'using "platforms/cpus/nrf52840.repl"'
    if board.count(original) != 1:
        raise ValueError("Unexpected nRF52840 DK board model")
    board_path = out / "nrf52840dk_nrf52840.repl"
    board_path.write_text(board.replace(original, f'using "{cpu_path.resolve().as_posix()}"'))
    overlay = Path(__file__).with_name("nrf52840-dk.repl").read_text()
    platform = out / "nrf52840-dk.repl"
    platform.write_text(overlay.replace('using "platforms/boards/nrf52840dk_nrf52840.repl"',
                                        f'using "{board_path.resolve().as_posix()}"'))
    return platform, model
