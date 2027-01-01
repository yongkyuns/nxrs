"""Bounded console commands against a native NuttX SIM image."""

from contextlib import contextmanager
import os
import select
import subprocess
import time


def read_until(process, marker, timeout=10):
    transcript = bytearray()
    deadline = time.monotonic() + timeout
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


def command(process, line, timeout=10):
    process.stdin.write(line + b"\n")
    process.stdin.flush()
    return read_until(process, b"nsh> ", timeout)


@contextmanager
def console(image, directory, *arguments):
    with subprocess.Popen(
        [str(image.resolve()), *arguments], cwd=directory, stdin=subprocess.PIPE,
        stdout=subprocess.PIPE, stderr=subprocess.STDOUT,
    ) as process:
        try:
            read_until(process, b"nsh> ")
            yield process
        finally:
            process.terminate()
            try:
                process.wait(timeout=5)
            except subprocess.TimeoutExpired:
                process.kill()
                process.wait()
