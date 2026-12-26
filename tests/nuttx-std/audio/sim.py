#!/usr/bin/env python3
"""Run real NuttX microphone capture against a known native PCM file."""

import argparse
from pathlib import Path
import struct
import sys
import tempfile

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
from sim_console import command, console


def main(image):
    # Eight independent, distinct PCM blocks. Reopening starts at sample zero.
    samples = [(index * 251) % 65536 - 32768 for index in range(8 * 320)]
    with tempfile.TemporaryDirectory(prefix="nxrs-audio-") as directory:
        Path(directory, "pcm_in0_16000_1_16.pcm").write_bytes(
            struct.pack(f"<{len(samples)}h", *samples)
        )
        with console(image, directory) as process:
            command(process, b"mount -t hostfs -o fs=. /audio-fixture")
            assert b"fixture-mount:0\n" in command(process, b"echo fixture-mount:$?")
            output = command(process, b"audio_capture --verify-fixture")
            assert b"audio-capture: session 2 returned four full blocks and stopped" in output
            assert b"audio-capture: ordered blocks verified, rejection retained, reopened" in output
            assert b"audio-test:0\n" in command(process, b"echo audio-test:$?")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("image", type=Path)
    main(parser.parse_args().image)
