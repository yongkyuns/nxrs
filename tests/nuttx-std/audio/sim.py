#!/usr/bin/env python3
"""Run real NuttX microphone capture against a known native PCM file."""

import argparse
import os
from pathlib import Path
import select
import struct
import subprocess
import tempfile
import time


def read_until(process, marker):
    transcript = bytearray()
    deadline = time.monotonic() + 10
    while marker not in transcript:
        remaining = deadline - time.monotonic()
        if remaining <= 0 or not select.select([process.stdout], [], [], remaining)[0]:
            raise TimeoutError(transcript.decode(errors="replace"))
        chunk = os.read(process.stdout.fileno(), 4096)
        if not chunk:
            raise RuntimeError(transcript.decode(errors="replace"))
        transcript.extend(chunk.replace(b"\r", b""))
        if len(transcript) > 64 * 1024:
            raise RuntimeError("Unexpected console output")
    print(transcript.decode(errors="replace"), end="", flush=True)
    return transcript


def command(process, line):
    process.stdin.write(line + b"\n")
    process.stdin.flush()
    return read_until(process, b"nsh> ")


def main(image):
    # Eight independent, distinct PCM blocks. Reopening starts at sample zero.
    samples = [(index * 251) % 65536 - 32768 for index in range(8 * 320)]
    with tempfile.TemporaryDirectory(prefix="nxrs-audio-") as directory:
        Path(directory, "pcm_in0_16000_1_16.pcm").write_bytes(
            struct.pack(f"<{len(samples)}h", *samples)
        )
        with subprocess.Popen(
            [str(image.resolve())], cwd=directory, stdin=subprocess.PIPE,
            stdout=subprocess.PIPE, stderr=subprocess.STDOUT,
        ) as process:
            try:
                read_until(process, b"nsh> ")
                command(process, b"mount -t hostfs -o fs=. /audio-fixture")
                assert b"fixture-mount:0\n" in command(process, b"echo fixture-mount:$?")
                output = command(process, b"audio_capture --verify-fixture")
                assert b"audio-capture: session 2 returned four full blocks and stopped" in output
                assert b"audio-capture: ordered blocks verified, rejection retained, reopened" in output
                assert b"audio-test:0\n" in command(process, b"echo audio-test:$?")
            finally:
                process.terminate()
                try:
                    process.wait(timeout=5)
                except subprocess.TimeoutExpired:
                    process.kill()
                    process.wait()


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("image", type=Path)
    main(parser.parse_args().image)
