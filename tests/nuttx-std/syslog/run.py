#!/usr/bin/env python3
"""Run the native syslog measurement on a NuttX QEMU target."""
import argparse
import os
from pathlib import Path
import re
import selectors
import subprocess
import time


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("image", type=Path)
    parser.add_argument("--qemu", default="qemu-system-arm")
    parser.add_argument("--machine", choices=("mps2-an521", "esp32s3"), default="mps2-an521")
    parser.add_argument("--qemu-data", type=Path)
    parser.add_argument("--log", type=Path, required=True)
    parser.add_argument("--raw", action="store_true")
    args = parser.parse_args()
    command = [args.qemu, "-machine", args.machine, "-display", "none",
               "-serial", "stdio", "-monitor", "none", "-nic", "none",
               "-no-reboot", "-icount", "shift=3,sleep=off"]
    if args.machine == "esp32s3":
        command.extend(["-smp", "2", "-snapshot", "-drive",
                        f"file={args.image.resolve()},if=mtd,format=raw"])
    else:
        command.extend(["-kernel", str(args.image)])
    if args.qemu_data:
        command.extend(["-L", str(args.qemu_data)])
    with subprocess.Popen(command, stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                          stderr=subprocess.STDOUT) as process, args.log.open("wb") as log:
        selector = selectors.DefaultSelector()
        selector.register(process.stdout, selectors.EVENT_READ)
        data = bytearray()
        started = time.monotonic()
        sent = False
        try:
            while time.monotonic() - started < 120:
                if not selector.select(timeout=0.25):
                    if process.poll() is not None:
                        raise RuntimeError("QEMU exited before completion")
                    continue
                chunk = os.read(process.stdout.fileno(), 32768)
                if not chunk:
                    raise RuntimeError("QEMU console closed")
                data.extend(chunk)
                log.write(chunk)
                log.flush()
                if not sent and b"nsh> " in data:
                    for byte in (b"syslog_probe raw\n" if args.raw else b"syslog_probe\n"):
                        process.stdin.write(bytes([byte]))
                        process.stdin.flush()
                        time.sleep(0.002)
                    sent = True
                if re.search(rb"PANIC|panicked at|Assertion failed|Hard Fault", data):
                    raise RuntimeError("guest reported a fatal diagnostic")
                if b"SYSLOG_PROBE PASS concurrent_messages=160 rounds=20" in data:
                    rows = re.findall(rb"SYSLOG_BENCH [^\r\n]+", data)
                    assert len(rows) == 9, "missing measurement rows"
                    for row in rows:
                        print(row.decode())
                    stack = re.search(rb"SYSLOG_MIN_STACK [^\r\n]+", data)
                    assert stack, "missing minimum-stack measurement"
                    print(stack.group().decode())
                    print("PASS: bounded native syslog and concurrent message integrity")
                    return
            raise RuntimeError("timed out waiting for syscall qualification")
        finally:
            selector.close()
            process.terminate()
            try:
                process.wait(timeout=5)
            except subprocess.TimeoutExpired:
                process.kill()
                process.wait(timeout=5)


if __name__ == "__main__":
    main()
