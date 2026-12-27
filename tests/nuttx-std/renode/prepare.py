"""Prepare the pinned model corrections without modifying Renode itself."""
import hashlib
import os
from pathlib import Path
import subprocess


# Renode 1.17.1, renode-infrastructure 137582ff0564c25f0bf3ea24870018c87a66f88c.
MODELS = {
    "rtc": ("Timers", "NRF52840_RTC", "NRF52840_RTC_Overflow", 3,
            "e9c0780c8498f29b161a2fa64fc321bd0da470ddce2321faf3df7078b66e716a",
            "0001-nrf52840-rtc-overflow.patch"),
    "pdm": ("Sound", "NRF52840_PDM", "NRF52840_PDM_Buffered", 1,
            "01af5ef22286f0a7c2f73cd2fa1e00ee7b6c4cf3a68a26bff1effb9e9bae2b4a",
            "0002-nrf52840-pdm-buffer-ownership.patch"),
    "twim": ("I2C", "NRF52840_I2C", "NRF52840_TWIM", 2, None, None),
    "max30208": ("Sensors", "MAX30208", "MAX30208_AutoIncrement", 0,
                 "576287be3864637d2083b177d4eb5257a9ca3e1a0122e82de83f232c3ecfe354",
                 "0003-max30208-register-autoincrement.patch"),
}


def prepare(sources, platforms, out):
    out.mkdir(parents=True)
    cpu = (platforms / "cpus/nrf52840.repl").read_text()
    models = []
    patches = Path(__file__).resolve().parents[3] / "upstream/renode/patches"
    for kind, source in sources.items():
        namespace, name, replacement, count, checksum, patch = MODELS[kind]
        content = source.read_bytes()
        if checksum is not None and hashlib.sha256(content).hexdigest() != checksum:
            raise ValueError(f"{kind} model must match the pinned Renode 1.17.1 source")
        model = out / (f"{name}.cs" if patch else source.name)
        model.write_text(content.decode("utf-8-sig"))
        if patch:
            subprocess.run(["git", "apply", "--no-index", str(patches / patch)], cwd=out,
                           env={**os.environ, "GIT_CEILING_DIRECTORIES": str(out.resolve().parent)},
                           check=True)
        original = f"{namespace}.{name} @"
        if cpu.count(original) != count:
            raise ValueError(f"Unexpected number of {kind} instances in the installed platform")
        cpu = cpu.replace(original, f"{namespace}.{replacement} @")
        models.append(model)
    cpu_path = out / "nrf52840.repl"
    cpu_path.write_text(cpu)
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
    return platform, models
