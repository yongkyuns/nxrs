#!/usr/bin/env python3
"""Run the NuttX Dynamixel fixture with a Protocol 2.0 peer on QEMU UART1."""

import argparse
from contextlib import contextmanager
import os
from pathlib import Path
import selectors
import socket
import struct
import subprocess
import tempfile
import time

HEADER = bytes.fromhex("ff ff fd 00 fe")
IMU_ID = 200
JOINT_IDS = (20, 21, 22, 23, 24, 30, 31, 32, 33, 34, 10, 11, 12, 13, 14)
DEVICE_IDS = (IMU_ID, *JOINT_IDS)
IMU_DATA = bytes.fromhex("ff ff fd fd 01 02 03 04 05 06 07 08")
PROMPT = b"nsh> "


def crc16(data, state=0):
    for byte in data:
        state ^= byte << 8
        for _ in range(8):
            state = ((state << 1) ^ (0x8005 if state & 0x8000 else 0)) & 0xFFFF
    return state


def packets(buffer, chunk):
    buffer.extend(chunk)
    while len(buffer) >= 7:
        length = int.from_bytes(buffer[5:7], "little")
        if buffer[:5] != HEADER or not 8 <= length <= 87:
            raise ValueError(f"Invalid Dynamixel prefix {buffer[:7].hex()}")
        end = 7 + length
        if len(buffer) < end:
            return
        packet = bytes(buffer[:end])
        del buffer[:end]
        if crc16(packet[:-2]) != int.from_bytes(packet[-2:], "little"):
            raise ValueError(f"Invalid Dynamixel request CRC {packet.hex()}")
        address, width = struct.unpack_from("<HH", packet, 8)
        yield packet[7], address, width, packet[12:-2]


def reply(ids, blocks):
    width = len(blocks[0])
    frame = bytearray(HEADER + struct.pack("<HB", 1 + len(ids) * (width + 4), 0x55))
    state = crc16(frame)
    for device, data in zip(ids, blocks, strict=True):
        record = bytes((0, device)) + data
        check = struct.pack("<H", crc16(record, state))
        frame.extend(record + check)
        state = crc16(record + check, state)
    return frame


class Peer:
    def __init__(self, case):
        self.case = case
        self.pending = bytearray()
        self.torque_reads = 0
        self.feedback_reads = 0

    def receive(self, chunk, wire):
        for instruction, address, width, params in packets(self.pending, chunk):
            if instruction != 0x8A:
                raise ValueError(f"Unexpected instruction {instruction:#x} in read-only fixture")
            ids = tuple(params)
            preflight_ids = JOINT_IDS if self.torque_reads == 0 else (11,)
            feedback_ids = DEVICE_IDS if self.torque_reads == 1 else (11,)
            if (address, width) == (64, 1) and ids == preflight_ids:
                self.torque_reads += 1
                blocks = [bytes([self.case == "torque" and device == JOINT_IDS[-1]]) for device in ids]
            elif (address, width) == (124, 12) and self.torque_reads and ids == feedback_ids:
                self.feedback_reads += 1
                if self.case == "timeout":
                    continue
                blocks = [
                    IMU_DATA if device == IMU_ID
                    else struct.pack("<hHii", 0, 900, -device, 4 * self.feedback_reads + device)
                    for device in ids
                ]
            else:
                raise ValueError(f"Unexpected register request {(address, width, ids)}")

            frame = reply(ids, blocks)
            if self.case == "crc" and address == 124:
                frame[-1] ^= 1
            wire.sendall(frame)


def wait_for_prompt(events, process, wire, peer, transcript, offset, timeout):
    deadline = time.monotonic() + timeout
    while (remaining := deadline - time.monotonic()) > 0:
        for key, _ in events.select(remaining):
            if key.fileobj is wire:
                chunk = wire.recv(4096)
                if not chunk:
                    raise RuntimeError("QEMU UART1 closed")
                peer.receive(chunk, wire)
            else:
                chunk = os.read(process.stdout.fileno(), 4096)
                if not chunk:
                    raise RuntimeError(f"QEMU console closed: {transcript[-4000:]!r}")
                transcript.extend(chunk)
                if PROMPT in transcript[offset:]:
                    return bytes(transcript[offset:])
    raise TimeoutError(f"No NuttX shell prompt: {transcript[-4000:]!r}")


def expect(output, marker):
    if marker not in output:
        raise AssertionError(f"Expected {marker!r}, got {output!r}")


@contextmanager
def qemu_shell(args, peer, log_name):
    transcript = bytearray()
    with tempfile.TemporaryDirectory(prefix="nxrs-dxl-", dir="/tmp") as folder:
        port = Path(folder) / "u1"
        with socket.socket(socket.AF_UNIX) as listener, selectors.DefaultSelector() as events:
            listener.bind(str(port))
            listener.listen()
            listener.settimeout(8)
            command = [
                args.qemu, "-machine", "esp32s3", "-smp", "2", "-display", "none",
                "-serial", "stdio", "-serial", f"unix:{port}", "-serial", "none",
                "-monitor", "none", "-nic", "none", "-no-reboot", "-snapshot",
                "-drive", f"file={args.image.resolve()},if=mtd,format=raw",
            ]
            if args.qemu_data:
                command.extend(("-L", str(args.qemu_data.resolve())))
            with subprocess.Popen(
                command, stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.STDOUT
            ) as process:
                try:
                    wire, _ = listener.accept()
                    with wire:
                        events.register(wire, selectors.EVENT_READ)
                        events.register(process.stdout, selectors.EVENT_READ)
                        wait_for_prompt(events, process, wire, peer, transcript, 0, 15)

                        def invoke(command, timeout):
                            offset = len(transcript)
                            process.stdin.write(f"{command}\n".encode())
                            process.stdin.flush()
                            return wait_for_prompt(
                                events, process, wire, peer, transcript, offset, timeout
                            )

                        yield invoke
                finally:
                    if process.poll() is None:
                        process.terminate()
                        try:
                            process.wait(timeout=3)
                        except subprocess.TimeoutExpired:
                            process.kill()
                            process.wait()
                    if args.log_dir:
                        (args.log_dir / f"{log_name}.log").write_bytes(transcript)


def run(args, case):
    peer = Peer(case)
    try:
        with qemu_shell(args, peer, case) as invoke:
            def fixture(samples, ids):
                joined = ",".join(map(str, ids))
                return invoke(f"microduck_dxl {samples} {joined}", 8 + samples / 25)

            count = args.samples if case == "good" else 1
            result = fixture(count, DEVICE_IDS)
            if case == "good":
                expect(result, f"samples={count} slowest_read_us=".encode())
                expect(result, f"id=11 position={4 * count + 11} velocity=-11".encode())
                expect(result, b"id=200 imu_raw=[ff, ff, fd, fd,")
                if (peer.torque_reads, peer.feedback_reads) != (1, count):
                    raise AssertionError("Wrong number of exchanges before reopening")
                reopened = fixture(1, (11,))
                expect(reopened, b"samples=1 slowest_read_us=")
                expect(reopened, f"id=11 position={4 * (count + 1) + 11} velocity=-11".encode())
                expected_counts = (2, count + 1)
            else:
                expect(result, {
                    "torque": b"id=14 has torque enabled",
                    "crc": b"CrcMismatch",
                    "timeout": b"TimedOut",
                }[case])
                expect(fixture(1, (11,)), b"ResourceBusy")
                expected_counts = (1, 0 if case == "torque" else 1)
            if (peer.torque_reads, peer.feedback_reads) != expected_counts:
                raise AssertionError(f"Wrong exchanges in {case}")
    except (AssertionError, RuntimeError, TimeoutError, ValueError) as error:
        raise RuntimeError(f"{case} after {peer.torque_reads} torque reads and "
                           f"{peer.feedback_reads} feedback reads: {error}") from error
    print(f"PASS {case} torque_reads={peer.torque_reads} feedback_reads={peer.feedback_reads}", flush=True)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("image", type=Path)
    parser.add_argument("--qemu", default="qemu-system-xtensa")
    parser.add_argument("--qemu-data", type=Path)
    parser.add_argument("--log-dir", type=Path)
    parser.add_argument("--samples", type=int, default=500)
    args = parser.parse_args()
    if args.samples < 1:
        parser.error("--samples must be positive")
    if args.log_dir:
        args.log_dir.mkdir(parents=True, exist_ok=True)
    for case in ("good", "torque", "crc", "timeout"):
        run(args, case)
