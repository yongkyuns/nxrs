#!/usr/bin/env python3
"""Check the linked ESP32-S3 SMP/PSRAM atomic fallback (NuttX patch 0118)."""

import argparse
from pathlib import Path
import re
import subprocess


def check(build: Path) -> None:
    config = set((build / "resolved.config").read_text().splitlines())
    required = {
        "CONFIG_ARCH_CHIP_ESP32S3WROOM2N16R8V=y",
        "CONFIG_SMP=y",
        "CONFIG_SMP_NCPUS=2",
        "CONFIG_ESP32S3_SPIRAM=y",
        "CONFIG_LIBC_ATOMIC_IRQ=y",
    }
    if missing := required - config:
        raise ValueError(f"missing effective settings: {', '.join(sorted(missing))}")

    elf = build / "nuttx" / "nuttx"

    def objdump(*options: str) -> str:
        return subprocess.check_output(
            ["xtensa-esp32s3-elf-objdump", *options, str(elf)], text=True, timeout=30
        )

    symbols = [line.split() for line in objdump("-t").splitlines()]

    def symbol(name: str) -> tuple[int, int, str]:
        rows = [row for row in symbols if len(row) >= 5 and row[-1] == name]
        if len(rows) != 1:
            raise ValueError(f"expected one linked {name} symbol, found {len(rows)}")
        row = rows[0]
        return int(row[0], 16), int(row[-2], 16), row[-3]

    address, size, section = symbol("g_atomic_lock")
    if section not in {".dram0.bss", ".dram0.data"} or size != 4 or address % 4:
        raise ValueError("the atomic lock word must be aligned and in internal DRAM")

    for name, expected in [("atomic_lock", "s32c1i"), ("atomic_unlock", "s32i")]:
        start, size, section = symbol(name)
        if section != ".iram0.text":
            raise ValueError(f"{name} must reside in IRAM")
        disassembly = objdump("-d", "--no-show-raw-insn", f"--disassemble={name}")
        instructions = re.findall(r"^[ \t]*[0-9a-f]+:[ \t]+(\w+(?:\.\w+)?)\b([^\n]*)",
                                  disassembly, re.MULTILINE)
        for opcode, operands in instructions:
            # A generic spinlock call can reenter this software atomic fallback.
            if opcode.startswith("call") or opcode == "jx" or (
                opcode == "j" and not start <= int(operands.split()[0], 16) < start + size
            ):
                raise ValueError(f"{name} transfers control outside the atomic fallback: {opcode}{operands}")
        if not any(opcode.split(".")[0] == expected for opcode, _ in instructions):
            raise ValueError(f"{name} is missing the native {expected} instruction")

    print("PASS: WROOM SMP/PSRAM atomic fallback uses leaf IRAM helpers and an internal-DRAM lock")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("build", type=Path)
    try:
        check(parser.parse_args().build)
    except (OSError, ValueError, subprocess.SubprocessError) as error:
        parser.exit(1, f"WROOM atomic fallback: {error}\n")
