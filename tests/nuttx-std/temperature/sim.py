#!/usr/bin/env python3
"""Verify temperature conversion and retirement twice on the same NuttX image."""
from pathlib import Path
import sys
import tempfile

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
from sim_console import command, console

with tempfile.TemporaryDirectory(prefix="nxrs-temperature-") as directory:
    with console(Path(sys.argv[1]), directory) as process:
        for _ in range(2):
            result = command(process, b"temperature_conversion")
            assert b"+36.25 C" in result and b"-0.50 C" in result
            assert b"TEMPERATURE PASS one conversion, timeout, retirement and reopen" in result
            assert b"status:0\n" in command(process, b"echo status:$?")
