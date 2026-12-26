#!/usr/bin/env python3
"""Run the generated optical instance through the native NuttX SIM device model."""
import argparse
import os
from pathlib import Path
import select
import subprocess
import time


def read_until(process, marker, timeout=10):
    deadline = time.monotonic() + timeout
    output = bytearray()
    while marker not in output:
        remaining = deadline - time.monotonic()
        if remaining <= 0 or not select.select([process.stdout], [], [], remaining)[0]:
            raise TimeoutError(output.decode(errors="replace"))
        chunk = os.read(process.stdout.fileno(), 4096)
        if not chunk:
            raise RuntimeError("NuttX exited before expected output")
        print(chunk.decode(errors="replace"), end="", flush=True)
        output.extend(chunk.replace(b"\r", b""))
    return output


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("image", type=Path)
    parser.add_argument("--periodic", action="store_true")
    args = parser.parse_args()
    with subprocess.Popen([str(args.image.resolve())], stdin=subprocess.PIPE,
                          stdout=subprocess.PIPE, stderr=subprocess.STDOUT) as process:
        try:
            read_until(process, b"nsh> ")
            process.stdin.write(b"ppg_capture" + (b" --periodic" if args.periodic else b"") + b"\n")
            process.stdin.flush()
            output = read_until(process, b"nsh> ")
            assert b"PPG cycle 1:" in output and b"PPG cycle 2:" in output, output
            assert b"PPG: ordered clock, overflow and cancellation verified" in output, output
            process.stdin.write(b"echo status:$?\n")
            process.stdin.flush()
            assert b"status:0" in read_until(process, b"nsh> ")
        finally:
            process.terminate()
            process.wait(timeout=5)


if __name__ == "__main__":
    main()
