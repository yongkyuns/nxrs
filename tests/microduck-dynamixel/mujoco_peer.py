#!/usr/bin/env python3
"""Run the real NuttX Microduck controller against MuJoCo through UART1."""

import argparse
import json
import math
from pathlib import Path
import struct
import sys
import time

import mujoco
import numpy as np

from emulate import DEVICE_IDS, IMU_ID, JOINT_IDS, expect, packets, qemu_shell, reply

sys.path.insert(0, str(Path(__file__).resolve().parents[2] / "tools/microduck"))
from pil import Body, ProcessLink, Reference, Session, Targets

ANGLE = 2 * math.pi / 4096
SPEED = 0.229 * math.tau / 60
GYRO = math.radians(0.0175)
PEER_REGISTER = 0x7FFF
GAIN = 200
STAND_STEPS = 100


def feedback(body):
    sensors = body.sensors()
    gx, gy, gz = sensors[:3]
    w, x, y, z = body.data.qpos[body.trunk_qpos + 3:body.trunk_qpos + 7]
    # Compose trunk-to-world with the reference mount's +90° about Y.
    mounted = np.array([w - y, x - z, w + y, x + z]) / math.sqrt(2)
    if mounted[0] < 0:
        mounted = -mounted
    imu = struct.pack("<3h3e", *[round(value / GYRO) for value in (-gz, gy, gx)], *mounted[1:])
    position = np.clip(np.rint((sensors[6:21] + math.pi) / ANGLE), 0, 4095).astype(int)
    velocity = np.rint(sensors[21:] / SPEED).astype(int)
    blocks = [imu, *(struct.pack("<hHii", 0, 0, rate, count)
                      for rate, count in zip(velocity, position, strict=True))]

    # Reconstruct the quantized observation with MuJoCo's quaternion transform
    # for the independent host inference comparison.
    raw_x, raw_y, raw_z, *xyz = struct.unpack("<3h3e", imu)
    rotation = np.array([math.sqrt(max(0, 1 - np.dot(xyz, xyz))), *xyz])
    rotation /= np.linalg.norm(rotation)
    matrix = np.empty(9)
    mujoco.mju_quat2Mat(matrix, rotation)
    sx, sy, sz = -matrix[6:]
    decoded = np.concatenate((
        np.array([raw_z, raw_y, -raw_x]) * GYRO,
        [sz, sy, -sx],
        position * ANGLE - math.pi,
        velocity * SPEED,
    )).astype(np.float32)
    # Quaternion vector quantization grows near w=0. Bound the resulting
    # unit-vector error from the actual difference between the rotations.
    gravity_error = 2 * np.linalg.norm(rotation - mounted)
    bounds = (GYRO / 2 + 1e-6, gravity_error + 1e-6, ANGLE + 1e-6, SPEED / 2 + 1e-6)
    for values, bound in zip(np.split(decoded - sensors, [3, 6, 21]), bounds, strict=True):
        if np.max(abs(values)) > bound:
            raise ValueError(f"Feedback exceeds its quantization bound {bound}")
    return blocks, decoded


class RobotPeer:
    def __init__(self, body, steps, fault=None):
        self.body = body
        self.steps = steps
        self.fault = fault
        self.buffer = bytearray()
        self.checks = 0
        self.feedback_reads = 0
        self.observation = None
        self.frames = []
        self.minimum_height = math.inf
        self.maximum_tilt = 0.0

    def receive(self, chunk, wire):
        for instruction, address, width, params in packets(self.buffer, chunk):
            if (instruction, address, width, tuple(params)) == (0x8A, PEER_REGISTER, 4, (IMU_ID,)):
                if self.checks or self.feedback_reads:
                    raise ValueError("Unexpected peer identification request")
                self.checks += 1
                wire.sendall(reply((IMU_ID,), [b"NXRS"]))
            elif (instruction, address, width, tuple(params)) == (0x8A, 124, 12, DEVICE_IDS):
                if (self.checks != 1 or self.feedback_reads != len(self.frames)
                        or self.observation is not None or len(self.frames) > self.steps):
                    raise ValueError("Feedback requested out of order")
                self.feedback_reads += 1
                if self.fault == "confirmation" and self.frames:
                    continue
                blocks, self.observation = feedback(self.body)
                response = reply(DEVICE_IDS, blocks)
                if self.fault == "feedback":
                    response[-1] ^= 1
                wire.sendall(response)
            elif (instruction, address, width) == (0x83, 116, 4):
                self.apply_targets(params)
            else:
                raise ValueError(f"Unexpected Dynamixel transaction {(instruction, address, width)}")

    def apply_targets(self, params):
        if self.observation is None or self.fault == "feedback" or len(self.frames) >= self.steps:
            raise ValueError("Target write without valid feedback")
        ids, counts = zip(*struct.iter_unpack("<BI", params))
        if ids != JOINT_IDS or max(counts) > 4095:
            raise ValueError("Invalid joint target IDs or counts")
        positions = tuple(count * ANGLE - math.pi for count in counts)
        self.body.advance(Targets(0, GAIN, 0, positions))
        self.frames.append((self.observation, positions))
        self.observation = None
        start = self.body.trunk_qpos
        height, _, x, y, _ = self.body.data.qpos[start + 2:start + 7]
        self.minimum_height = min(self.minimum_height, height)
        self.maximum_tilt = max(self.maximum_tilt, math.degrees(math.acos(
            np.clip(1 - 2 * (x*x + y*y), -1, 1)
        )))


def verify_reference(args, frames):
    link = ProcessLink(args.native)
    try:
        session = Session(link, 2)
        reference = Reference(args.onnx)
        command = np.zeros(11, dtype=np.float32)
        maximum_error = 0.0
        for index, (sensors, actual) in enumerate(frames):
            if index == STAND_STEPS:
                command[0] = .25
            expected = session.step(sensors, command)
            action_error, position_error = reference.compare(sensors, command, expected)
            if max(action_error, position_error) > 1e-4:
                raise ValueError(f"Host reference mismatch at step {index}")
            maximum_error = max(maximum_error, float(np.max(abs(np.asarray(actual) - expected.positions))))
        session.stop()
        link.finish()
    finally:
        link.close()
    if maximum_error > ANGLE + 1e-4:
        raise ValueError(f"Guest position diverged by more than one encoder count: {maximum_error} rad")
    return maximum_error


def run(args):
    peer = RobotPeer(Body(args.upstream, seed=1), args.steps)
    start = time.monotonic()
    with qemu_shell(args, peer, "mujoco") as invoke:
        result = invoke(f"microduck_dxl mujoco {args.steps}", 20 + args.steps / 5)
        if f"MICRODUCK_DXL_PIL steps={args.steps}".encode() not in result:
            raise AssertionError(
                f"Guest stopped after {len(peer.frames)} writes and {peer.feedback_reads} reads: {result!r}"
            )
    wall_seconds = time.monotonic() - start
    elapsed = peer.body.data.time
    if (peer.checks != 1 or peer.feedback_reads != args.steps + 1 or len(peer.frames) != args.steps
            or not math.isclose(elapsed, args.steps * .020)):
        raise AssertionError("Incomplete controller-to-servo loop")
    forward = peer.body.data.qpos[peer.body.trunk_qpos]
    if peer.minimum_height < .10 or peer.maximum_tilt > 20 or (args.steps >= 300 and forward < .35):
        raise AssertionError("MuJoCo robot fell or failed to walk")
    error = verify_reference(args, peer.frames)

    corrupt = RobotPeer(Body(args.upstream, seed=1), 1, fault="feedback")
    with qemu_shell(args, corrupt, "mujoco-bad-feedback") as invoke:
        expect(invoke("microduck_dxl mujoco 1", 15), b"CrcMismatch")
        expect(invoke("microduck_dxl mujoco 1", 15), b"ResourceBusy")
    if corrupt.frames or corrupt.body.data.time:
        raise AssertionError("Corrupt feedback advanced physics")

    unconfirmed = RobotPeer(Body(args.upstream, seed=1), 2, fault="confirmation")
    with qemu_shell(args, unconfirmed, "mujoco-missing-confirmation") as invoke:
        expect(invoke("microduck_dxl mujoco 2", 15), b"Write(Io(Kind(TimedOut)))")
        expect(invoke("microduck_dxl mujoco 1", 15), b"ResourceBusy")
    if len(unconfirmed.frames) != 1:
        raise AssertionError("Controller retried or continued after an unconfirmed write")

    print(json.dumps({
        "target_updates": len(peer.frames),
        "simulated_seconds": elapsed,
        "wall_seconds": wall_seconds,
        "forward_m": forward,
        "min_trunk_m": peer.minimum_height,
        "max_tilt_deg": peer.maximum_tilt,
        "max_target_error_rad": error,
        "bad_feedback_target_updates": len(corrupt.frames),
        "unconfirmed_target_updates": len(unconfirmed.frames),
    }, indent=2))


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("image", type=Path)
    parser.add_argument("--qemu", default="qemu-system-xtensa")
    parser.add_argument("--qemu-data", type=Path)
    parser.add_argument("--log-dir", type=Path)
    parser.add_argument("--upstream", type=Path, required=True)
    parser.add_argument("--native", type=Path, required=True)
    parser.add_argument("--onnx", type=Path, required=True)
    parser.add_argument("--steps", type=int, default=500)
    args = parser.parse_args()
    if args.steps < 1:
        parser.error("--steps must be positive")
    if args.log_dir:
        args.log_dir.mkdir(parents=True, exist_ok=True)
    run(args)
