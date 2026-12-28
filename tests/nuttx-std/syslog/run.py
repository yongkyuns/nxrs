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
    mode = parser.add_mutually_exclusive_group()
    mode.add_argument("--raw", action="store_true")
    mode.add_argument("--allocations", action="store_true",
                      help="require native heap-request instrumentation")
    parser.add_argument("--wall-clock", action="store_true", help="omit instruction counting for a scheduling check")
    args = parser.parse_args()
    command = [args.qemu, "-machine", args.machine, "-display", "none",
               "-serial", "stdio", "-monitor", "none", "-nic", "none",
               "-no-reboot"]
    if not args.wall_clock:
        command.extend(["-icount", "shift=3,sleep=off"])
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
            while time.monotonic() - started < 240:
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
                    probe = b"syslog_probe"
                    if args.raw:
                        probe += b" raw"
                    if args.allocations:
                        probe += b" allocations"
                    for byte in probe + b"\n":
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
                    formats = re.findall(rb"SYSLOG_FORMAT [^\r\n]+", data)
                    expected = {(case, mode) for case in (
                        "text32", "text64", "text128", "text256", "i32", "u32",
                        "i64", "u64", "hex32", "f32", "f64", "imu", "gnss",
                    ) for mode in ("native", "rust")}
                    expected.update((case, "fixed") for case in ("f32", "f64", "imu", "gnss"))
                    if args.raw:
                        expected.clear()
                    else:
                        assert b"SYSLOG_FORMAT_PARITY PASS" in data, "missing standard float parity check"
                    actual = [(case.decode(), mode.decode()) for case, mode in re.findall(
                        rb"SYSLOG_FORMAT case=(\w+) mode=(\w+)", data)]
                    assert set(actual) == expected and len(actual) == len(expected), "missing or duplicate format comparison"
                    for row in formats:
                        assert b"rust_allocator_calls=0" in row, "missing Rust allocation check"
                        if args.allocations:
                            assert b"native_requests=0" in row, "missing native allocation check"
                        print(row.decode())
                    wire_rows = re.findall(rb"LOG_WIRE [^\r\n]+", data)
                    ring_rows = re.findall(rb"LOG_RING [^\r\n]+", data)
                    expected_wire = {(mode, str(size).encode()) for mode in (b"json", b"protobuf")
                                     for size in (8, 32, 64, 96)}
                    expected_ring = {(mode, b"96") for mode in (b"json", b"protobuf")}
                    for rows, expected in ((wire_rows, expected_wire), (ring_rows, expected_ring)):
                        if args.raw:
                            expected = set()
                        actual = [re.search(rb"mode=(\w+) raw=(\d+)", row).groups() for row in rows]
                        assert set(actual) == expected and len(actual) == len(expected), "missing log wire measurements"
                        for row in rows:
                            assert b"rust_allocator_calls=0" in row
                            if args.allocations:
                                assert b"native_requests=0" in row
                            print(row.decode())
                    if args.allocations:
                        control = re.search(rb"SYSLOG_NATIVE_CONTROL user_requests=(\d+) kernel_requests=(\d+)", data)
                        assert control and int(control[1]) > 0, "missing native allocation positive control"
                        print(control.group().decode())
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
