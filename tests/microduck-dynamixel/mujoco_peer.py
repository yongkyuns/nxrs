#!/usr/bin/env python3
"""Run the real NuttX Microduck controller against MuJoCo through UART1."""

import argparse
import hashlib
import json
import math
from pathlib import Path
import struct
import sys
import time

from bam.model import load_model
import numpy as np

from emulate import DEVICE_IDS, IMU_ID, JOINT_IDS, expect, packets, qemu_shell, reply

sys.path.insert(0, str(Path(__file__).resolve().parents[2] / "tools/microduck"))
from pil import Body, ProcessLink, Reference, Session, Targets

ANGLE = 2 * math.pi / 4096
DXL_SPEED = 0.229 * math.tau / 60
HD1910_SPEED = 0.732 * math.tau / 60
HD1910_GOAL_TORQUE = 980
HD1910_GAIN = 5
HD1910_BAM_SHA256 = "ef2d51adfb1cc0831b9b02ca19aa9176fceecdf725148d084378d7d9a64afceb"
GYRO = math.radians(0.0175)
DXL_PEER_REGISTER = 0x7FFF
FEETECH_PEER_REGISTER = 0xF0
GAIN = 200
STAND_STEPS = 100


def feetech_packets(buffer, chunk):
    buffer.extend(chunk)
    while len(buffer) >= 4:
        length = buffer[3]
        if buffer[:3] != b"\xff\xff\xfe" or not 5 <= length <= 124:
            raise ValueError("Invalid Feetech request header")
        end = 4 + length
        if len(buffer) < end:
            return
        packet = bytes(buffer[:end])
        del buffer[:end]
        if sum(packet[2:]) & 0xFF != 0xFF:
            raise ValueError("Invalid Feetech request checksum")
        yield packet[4], packet[5], packet[6], packet[7:-1]


def feetech_reply(ids, blocks):
    response = bytearray()
    for device, data in zip(ids, blocks, strict=True):
        record = bytes((device, len(data) + 2, 0)) + data
        response.extend(b"\xff\xff" + record + bytes((~sum(record) & 0xFF,)))
    return response


def feedback(body, feetech):
    sensors = body.sensors()
    gx, gy, gz = sensors[:3]
    w, x, y, z = body.data.qpos[body.trunk_qpos + 3:body.trunk_qpos + 7]
    # Compose trunk-to-world with the reference mount's +90° about Y.
    mounted = np.array([w - y, x - z, w + y, x + z]) / math.sqrt(2)
    if mounted[0] < 0:
        mounted = -mounted
    imu = struct.pack("<3h3e", *[round(value / GYRO) for value in (-gz, gy, gx)], *mounted[1:])
    position = np.clip(np.rint((sensors[6:21] + math.pi) / ANGLE), 0, 4095).astype(int)
    speed_unit = HD1910_SPEED if feetech else DXL_SPEED
    velocity = np.rint(sensors[21:] / speed_unit).astype(int)
    raw = zip(velocity, position, strict=True)
    if feetech:
        blocks = [imu, *(struct.pack("<HH8x", count, abs(rate) | ((rate < 0) << 15))
                          for rate, count in raw)]
    else:
        blocks = [imu, *(struct.pack("<hHii", 0, 0, rate, count) for rate, count in raw)]

    # Round each physical-unit conversion as the guest does before policy input.
    # Replaying a series with slightly different float inputs changes policy history.
    raw_x, raw_y, raw_z, *xyz = struct.unpack("<3h3e", imu)
    f32 = np.float32
    x, y, z = map(f32, xyz)
    norm = x*x + y*y + z*z
    w = np.sqrt(max(f32(0), f32(1) - norm))
    unit = norm + w*w
    two = f32(2)
    gravity = [
        two * (x*x + y*y) / unit - f32(1),
        -two * (w*x + y*z) / unit,
        -two * (w*y - x*z) / unit,
    ]
    gyro_scale = f32(.0175) * f32(math.pi) / f32(180)
    speed_scale = f32(.732 if feetech else .229) * f32(math.tau) / f32(60)
    decoded = np.concatenate((
        np.array([raw_z, raw_y, -raw_x], dtype=f32) * gyro_scale,
        gravity,
        position.astype(f32) * f32(ANGLE) - f32(math.pi),
        velocity.astype(f32) * speed_scale,
    )).astype(f32)
    rotation = np.asarray([w, x, y, z], dtype=float)
    rotation /= np.linalg.norm(rotation)
    # Quaternion vector quantization grows near w=0. Bound the resulting
    # unit-vector error from the actual difference between the rotations.
    gravity_error = 2 * np.linalg.norm(rotation - mounted)
    bounds = (GYRO / 2 + 1e-6, gravity_error + 1e-6, ANGLE + 1e-6, speed_unit / 2 + 1e-6)
    for values, bound in zip(np.split(decoded - sensors, [3, 6, 21]), bounds, strict=True):
        if np.max(abs(values)) > bound:
            raise ValueError(f"Feedback exceeds its quantization bound {bound}")
    return blocks, decoded


class RobotPeer:
    def __init__(self, body, steps, feetech=False, fault=None):
        self.body = body
        self.steps = steps
        self.feetech = feetech
        self.fault = fault
        self.buffer = bytearray()
        self.checks = 0
        self.feedback_reads = 0
        self.observation = None
        self.frames = []
        self.minimum_height = math.inf
        self.maximum_tilt = 0.0

    def receive(self, chunk, wire):
        if self.feetech:
            parse, status = feetech_packets, feetech_reply
            read, marker, position, goal = 0x82, FEETECH_PEER_REGISTER, 56, (41, 7)
        else:
            parse, status = packets, reply
            read, marker, position, goal = 0x8A, DXL_PEER_REGISTER, 124, (116, 4)
        for instruction, address, width, params in parse(self.buffer, chunk):
            if (instruction, address, width, tuple(params)) == (read, marker, 4, (IMU_ID,)):
                if self.checks or self.feedback_reads:
                    raise ValueError("Unexpected peer identification request")
                self.checks += 1
                identity = b"FAIL" if self.fault == "identity" else b"NXRS"
                wire.sendall(status((IMU_ID,), [identity]))
            elif (instruction, address, width, tuple(params)) == (read, position, 12, DEVICE_IDS):
                if (self.checks != 1 or self.feedback_reads != len(self.frames)
                        or self.observation is not None or len(self.frames) > self.steps
                        or self.fault == "identity"):
                    raise ValueError("Feedback requested out of order")
                self.feedback_reads += 1
                if self.fault == "confirmation" and self.frames:
                    continue
                blocks, self.observation = feedback(self.body, self.feetech)
                response = status(DEVICE_IDS, blocks)
                if self.fault == "feedback":
                    response[-1] ^= 1
                wire.sendall(response)
            elif instruction == 0x83 and (address, width) == goal:
                self.apply_targets(params)
            else:
                raise ValueError(f"Unexpected servo transaction {(instruction, address, width)}")

    def apply_targets(self, params):
        if self.observation is None or self.fault == "feedback" or len(self.frames) >= self.steps:
            raise ValueError("Target write without valid feedback")
        if self.feetech:
            ids, accel, counts, torque, speed = zip(*struct.iter_unpack("<BBHHH", params))
            if any(accel) or any(speed) or any(limit != HD1910_GOAL_TORQUE for limit in torque):
                raise ValueError("Unexpected HD-1910 position command fields")
        else:
            ids, counts = zip(*struct.iter_unpack("<BI", params))
        if ids != JOINT_IDS or max(counts) > 4095:
            raise ValueError("Invalid joint target IDs or counts")
        positions = tuple(count * ANGLE - math.pi for count in counts)
        gain = HD1910_GAIN if self.feetech else GAIN
        self.body.advance(Targets(0, gain, 0, positions))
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
            error = float(np.max(abs(np.asarray(actual) - expected.positions)))
            if error > ANGLE + 1e-4:
                raise ValueError(f"Guest target error at step {index}: {error:.6f} rad")
            maximum_error = max(maximum_error, error)
        session.stop()
        link.finish()
    finally:
        link.close()
    return maximum_error


def run(args):
    feetech = args.bus == "feetech"
    command = "microduck_dxl mujoco-feetech" if feetech else "microduck_dxl mujoco"
    label = "FEETECH" if feetech else "DXL"
    if feetech and hashlib.sha256(args.hd1910_bam.read_bytes()).hexdigest() != HD1910_BAM_SHA256:
        raise ValueError("use the pinned HD-1910 BAM parameters from the fixture guide")

    def make_peer(steps, fault=None):
        if feetech:
            model = load_model(str(args.hd1910_bam))
            model.actuator.kp = HD1910_GAIN
            model.actuator.vin = 7.7
            body = Body(args.upstream, seed=1, bam_model=model, minimum_voltage=7.0)
            # BAM initializes this limiter in log replay, so seed it from the live pose.
            body.servos.model.actuator.q_target_smooth = body.servos.q_target.copy()
        else:
            body = Body(args.upstream, seed=1)
        return RobotPeer(body, steps, feetech, fault)

    peer = make_peer(args.steps)
    start = time.monotonic()
    with qemu_shell(args, peer, "mujoco") as invoke:
        result = invoke(f"{command} {args.steps}", 20 + args.steps / 5)
        if f"MICRODUCK_{label}_PIL steps={args.steps}".encode() not in result:
            raise AssertionError(
                f"Guest stopped after {len(peer.frames)} writes and {peer.feedback_reads} reads: {result!r}"
            )
    wall_seconds = time.monotonic() - start
    elapsed = peer.body.data.time
    if (peer.checks != 1 or peer.feedback_reads != args.steps + 1 or len(peer.frames) != args.steps
            or not math.isclose(elapsed, args.steps * .020)):
        raise AssertionError("Incomplete controller-to-servo loop")
    forward = peer.body.data.qpos[peer.body.trunk_qpos]
    # The reference walking threshold belongs to the XL330-trained configuration.
    if not feetech and (peer.minimum_height < .10 or peer.maximum_tilt > 20
                        or (args.steps >= 300 and forward < .35)):
        raise AssertionError("MuJoCo robot fell or failed to walk")
    error = verify_reference(args, peer.frames)

    if feetech:
        unknown = make_peer(1, fault="identity")
        with qemu_shell(args, unknown, "mujoco-bad-identity") as invoke:
            expect(invoke(f"{command} 1", 15), b"InvalidData")
        if unknown.checks != 1 or unknown.feedback_reads or unknown.frames:
            raise AssertionError("Unknown peer entered the control loop")

    corrupt = make_peer(1, fault="feedback")
    with qemu_shell(args, corrupt, "mujoco-bad-feedback") as invoke:
        expect(invoke(f"{command} 1", 15), b"Checksum" if feetech else b"CrcMismatch")
        expect(invoke(f"{command} 1", 15), b"ResourceBusy")
    if corrupt.frames or corrupt.body.data.time:
        raise AssertionError("Corrupt feedback advanced physics")

    unconfirmed = make_peer(2, fault="confirmation")
    with qemu_shell(args, unconfirmed, "mujoco-missing-confirmation") as invoke:
        expect(invoke(f"{command} 2", 15), b"Write(Io(Kind(TimedOut)))")
        expect(invoke(f"{command} 1", 15), b"ResourceBusy")
    if len(unconfirmed.frames) != 1:
        raise AssertionError("Controller retried or continued after an unconfirmed write")

    print(json.dumps({
        "bus": args.bus,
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
    parser.add_argument("--bus", choices=("dynamixel", "feetech"), default="dynamixel")
    parser.add_argument("--hd1910-bam", type=Path, help="pinned HD-1910 BAM parameter file")
    parser.add_argument("--steps", type=int, default=500)
    args = parser.parse_args()
    if (args.bus == "feetech") != (args.hd1910_bam is not None):
        parser.error("--bus feetech requires --hd1910-bam")
    if args.steps < 1:
        parser.error("--steps must be positive")
    if args.log_dir:
        args.log_dir.mkdir(parents=True, exist_ok=True)
    run(args)
