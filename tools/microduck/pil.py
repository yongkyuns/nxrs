#!/usr/bin/env python3
"""Run NXRS's Microduck controller against the official CPU MuJoCo body.

The controller runs in a native subprocess or on CoreS3 over USB. This host
owns only physics, drive intent and measurement. One checked target advances
exactly 20 ms of simulation; a missing/invalid answer never advances physics.
"""
from __future__ import annotations

import argparse
import contextlib
import gc
from dataclasses import dataclass
import hashlib
import importlib.metadata
import importlib.util
import io
import json
import math
import os
from pathlib import Path
import secrets
import select
import struct
import subprocess
import sys
import time
import zlib

import mujoco
import numpy as np

UPSTREAM_COMMIT = "5cb94acc14fdaeca0e0e2b20e076b18761db0aaf"
BAM_COMMIT = "7aa9bb8c2d6d926fb60972e3de121893a3d7d6ec"
ONNX_SHA256 = "ce894d30b3343036d499bfac1102bdaa58d59a21c1b58401ecb70fb6a2f63e0a"
JOINT_NAMES = (
    "left_hip_yaw", "left_hip_roll", "left_hip_pitch", "left_knee", "left_ankle",
    "neck_pitch", "head_pitch", "head_yaw", "head_roll", "mouth",
    "right_hip_yaw", "right_hip_roll", "right_hip_pitch", "right_knee", "right_ankle",
)
HOME = np.array([
    0, -.0873, -.4579, -.0049, .4530, .3491, .3491, 0, 0, 0,
    0, .0873, .4579, .0049, -.4530,
], dtype=np.float32)
POLICY_JOINTS = [j for j in range(15) if j != 9]
PERIOD = .020
HEADER = struct.Struct("<4sBBHII")
REPLY = struct.Struct("<IIHH29f")
INPUT = struct.Struct("<47f")
MAX_PAYLOAD = INPUT.size
STATUS = ("ok", "no_session", "wrong_session", "bad_sequence", "invalid_input",
          "conflicting_duplicate", "bad_request")


def frame(kind: int, session: int, step: int, payload: bytes = b"") -> bytes:
    if len(payload) > MAX_PAYLOAD or not session:
        raise ValueError("invalid frame size/session")
    packet = HEADER.pack(b"MDP1", kind, 0, len(payload), session, step) + payload
    return packet + struct.pack("<I", zlib.crc32(packet))


def read_exact(link, count: int, deadline: float) -> bytes:
    result = bytearray()
    while len(result) < count:
        result.extend(link.read(count - len(result), deadline))
    return bytes(result)


def read_frame(link, deadline: float) -> tuple[int, int, int, bytes]:
    header = read_exact(link, HEADER.size, deadline)
    magic, kind, flags, size, session, step = HEADER.unpack(header)
    if magic != b"MDP1" or flags or size > MAX_PAYLOAD or not session:
        raise ValueError("invalid PIL header; binary channel must have exclusive ownership")
    payload = read_exact(link, size, deadline)
    checksum, = struct.unpack("<I", read_exact(link, 4, deadline))
    if checksum != zlib.crc32(header + payload):
        raise ValueError("PIL response CRC mismatch")
    return kind, session, step, payload


class ProcessLink:
    """A native controller with the same bytes as the USB link (POSIX host)."""
    def __init__(self, executable: Path):
        self.process = subprocess.Popen(
            [str(executable.resolve()), "--stdio"], stdin=subprocess.PIPE,
            stdout=subprocess.PIPE, stderr=subprocess.PIPE,
        )

    def read(self, count: int, deadline: float) -> bytes:
        remaining = deadline - time.perf_counter()
        if remaining <= 0 or not select.select([self.process.stdout], [], [], remaining)[0]:
            raise TimeoutError("controller response timed out; simulation is paused")
        data = os.read(self.process.stdout.fileno(), count)
        if not data:
            raise EOFError("controller exited before its response")
        return data

    def write(self, data: bytes, deadline: float) -> None:
        remaining = deadline - time.perf_counter()
        if remaining <= 0 or not select.select([], [self.process.stdin], [], remaining)[1]:
            raise TimeoutError("controller input timed out")
        self.process.stdin.write(data)
        self.process.stdin.flush()

    def finish(self) -> str:
        self.process.stdin.close()
        self.process.stdin = None
        stdout, stderr = self.process.communicate(timeout=5)
        if self.process.returncode:
            raise RuntimeError(f"controller exited {self.process.returncode}: {stderr.decode(errors='replace')}")
        return (stdout + stderr).decode(errors="replace").strip()

    def close(self) -> None:
        if self.process.poll() is None:
            self.process.terminate()
            try:
                self.process.wait(timeout=2)
            except subprocess.TimeoutExpired:
                self.process.kill()
                self.process.wait()
        for handle in (self.process.stdin, self.process.stdout, self.process.stderr):
            if handle is not None:
                handle.close()


class PairingFile:
    """Own a temporary 0600 key file for the separately launched BLE sender."""

    def __init__(self, path: Path, key: bytes):
        self.path = path
        fd = os.open(path, os.O_WRONLY | os.O_CREAT | os.O_EXCL, 0o600)
        info = os.fstat(fd)
        self.identity = (info.st_dev, info.st_ino)
        try:
            with os.fdopen(fd, "wb") as output:
                output.write(key)
        except BaseException:
            self.close()
            raise

    def close(self):
        try:
            info = self.path.lstat()
            if (info.st_dev, info.st_ino) == self.identity:
                self.path.unlink()
        except FileNotFoundError:
            pass


class SerialLink:
    """Own the CoreS3 USB console from NSH launch through STOP and its report."""
    def __init__(self, port: str, timeout: float, bluetooth: bool = False,
                 pairing_file: Path | None = None):
        import serial

        if bluetooth != (pairing_file is not None):
            raise ValueError("BLE requires an exclusive local pairing file")
        self.pairing = None
        self.serial = serial.Serial(port=None, baudrate=115200, timeout=timeout,
                                    write_timeout=timeout)
        self.serial.dtr = False
        self.serial.rts = False
        self.serial.port = port
        self.serial.open()
        self.serial.reset_input_buffer()
        self.timeout = timeout
        try:
            self.serial.write(b"\n")
            self.until(b"nsh> ", time.perf_counter() + timeout)
            self.serial.write(b"microduck_pil --ble\n" if bluetooth else b"microduck_pil\n")
            deadline = time.perf_counter() + timeout
            if bluetooth:
                self.until(b"microduck PIL secure BLE ready\n", deadline)
                key = read_exact(self, 32, deadline)
                if not any(key):
                    raise ValueError("invalid pairing key")
                self.pairing = PairingFile(pairing_file, key)
            else:
                self.until(b"microduck PIL ready\n", deadline)
        except BaseException:
            self.close()
            raise

    def read(self, count: int, deadline: float) -> bytes:
        if os.name != "posix":
            self.serial.timeout = max(0, deadline - time.perf_counter())
            data = self.serial.read(count)
            if not data:
                raise TimeoutError("USB response timed out; simulation is paused")
            return data

        # Keep tty settings fixed. Only the readiness wait needs a per-frame deadline.
        fd = self.serial.fileno()
        while (remaining := deadline - time.perf_counter()) > 0:
            if not select.select([fd], [], [], remaining)[0]:
                break
            try:
                data = os.read(fd, count)
            except BlockingIOError:
                continue
            if not data:
                raise EOFError("USB disconnected; simulation is paused")
            return data
        raise TimeoutError("USB response timed out; simulation is paused")

    def write(self, data: bytes, deadline: float) -> None:
        if os.name != "posix":
            remaining = deadline - time.perf_counter()
            if remaining <= 0:
                raise TimeoutError("USB write deadline expired")
            self.serial.write_timeout = remaining
            if self.serial.write(data) != len(data):
                raise IOError("incomplete USB write")
            return

        fd = self.serial.fileno()
        pending = memoryview(data)
        while pending:
            remaining = deadline - time.perf_counter()
            if remaining <= 0 or not select.select([], [fd], [], remaining)[1]:
                raise TimeoutError("USB write deadline expired")
            try:
                written = os.write(fd, pending)
            except BlockingIOError:
                continue
            if not written:
                raise EOFError("USB disconnected")
            pending = pending[written:]

    def until(self, marker: bytes, deadline: float) -> bytes:
        text = bytearray()
        while not text.endswith(marker):
            text.extend(self.read(1, deadline))
            if len(text) > 16_384:
                raise ValueError("console did not enter the expected PIL state")
        return bytes(text)

    def finish(self) -> str:
        return self.until(b"nsh> ", time.perf_counter() + self.timeout).decode(errors="replace").strip()

    def close(self) -> None:
        try:
            self.serial.close()
        finally:
            if self.pairing is not None:
                self.pairing.close()


@dataclass(frozen=True)
class Targets:
    control_us: int
    gain: int
    clamped: int
    positions: tuple[float, ...]
    raw_actions: tuple[float, ...] = ()


class Session:
    def __init__(self, link, timeout: float):
        self.link, self.timeout = link, timeout
        self.id = secrets.randbelow(0xFFFFFFFF) + 1
        self.step_number = 0
        self.exchange(1, 0)

    def exchange(self, kind: int, step: int, payload: bytes = b"") -> Targets:
        deadline = time.perf_counter() + self.timeout
        self.link.write(frame(kind, self.id, step, payload), deadline)
        response, session, sequence, payload = read_frame(self.link, deadline)
        if (response, session, sequence, len(payload)) != (kind | 0x80, self.id, step, REPLY.size):
            raise ValueError("response does not match the one in-flight request")
        status, control_us, gain, clamped, *values = REPLY.unpack(payload)
        if status:
            reason = STATUS[status] if status < len(STATUS) else f"unknown status {status}"
            raise ValueError(f"controller refused step {step}: {reason}")
        if not all(math.isfinite(v) for v in values):
            raise ValueError("non-finite controller target")
        return Targets(control_us, gain, clamped, tuple(values[:15]), tuple(values[15:]))

    def step(self, sensors: np.ndarray, command: np.ndarray) -> Targets:
        payload = INPUT.pack(*sensors, *command)
        targets = self.exchange(2, self.step_number, payload)
        self.step_number += 1
        return targets

    def stop(self) -> None:
        self.exchange(3, self.step_number)


class Body:
    """Official Microduck geometry with BAM actuator dynamics, CPU-only."""
    def __init__(self, upstream: Path, seed: int, *, bam_model=None, minimum_voltage=None):
        self.upstream = upstream.resolve()
        commit = subprocess.check_output(
            ["git", "-C", str(self.upstream), "rev-parse", "HEAD"], text=True,
        ).strip()
        if commit != UPSTREAM_COMMIT:
            raise ValueError(f"Microduck RL must be checked out at {UPSTREAM_COMMIT}; got {commit}")
        installed = importlib.metadata.distribution("better-actuator-models")
        origin = json.loads(installed.read_text("direct_url.json") or "{}")
        if origin.get("vcs_info", {}).get("commit_id") != BAM_COMMIT:
            raise ValueError("install the pinned BAM Git revision from requirements-pil.txt")
        subprocess.run(["git", "-C", str(self.upstream), "diff", "--exit-code", "HEAD", "--",
                        "scripts/infer_policy.py", "src/mjlab_microduck/bam_servos.py",
                        "src/mjlab_microduck/robot/microduck"], check=True, capture_output=True)
        sys.path.insert(0, str(self.upstream / "src"))
        spec = importlib.util.spec_from_file_location(
            "microduck_sim_reference", self.upstream / "scripts/infer_policy.py",
        )
        reference = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(reference)
        scene = self.upstream / "src/mjlab_microduck/robot/microduck/scene.xml"
        # Reuse the official actuator setup, including motor-specific parameters,
        # current limit, voltage sag, friction and armature. Never reimplement it.
        if bam_model is None:
            bam_model = reference.load_bam_model(200.0, 7.4, None)
            motor_overrides = {}
        else:
            motor_overrides = {"per_joint_motors": ()}
        if minimum_voltage is None:
            minimum_voltage = reference.BAM_VIN_MIN
        with contextlib.redirect_stdout(io.StringIO()):
            self.model, self.data, self.servos, actuator_names = reference.load_mujoco_with_bam(
                str(scene), bam_model, .005, .1, minimum_voltage, **motor_overrides,
            )
        if set(actuator_names) != set(JOINT_NAMES):
            raise ValueError("simulation must contain exactly the 15 Microduck servos")
        self.to_actuator = np.array([JOINT_NAMES.index(name) for name in actuator_names])
        joints = [self.model.joint(name).id for name in JOINT_NAMES]
        self.qpos = self.model.jnt_qposadr[joints]
        self.qvel = self.model.jnt_dofadr[joints]
        self.trunk = self.model.body("trunk_base").id
        self.trunk_qpos = int(self.model.joint("trunk_base_freejoint").qposadr[0])
        gyro = self.model.sensor("imu_ang_vel")
        if int(gyro.dim[0]) != 3:
            raise ValueError("expected three-axis body gyro")
        self.gyro = int(gyro.adr[0])
        self.data.qpos[self.trunk_qpos:self.trunk_qpos + 7] = [0, 0, .125, 1, 0, 0, 0]
        self.data.qpos[self.qpos] = HOME
        self.servos.reset(self.data.qpos)
        self.delay = reference.BamCommandDelay(3, 6, seed=seed)
        self.delay.reset(HOME[self.to_actuator])
        mujoco.mj_forward(self.model, self.data)

    def sensors(self) -> np.ndarray:
        # mj_step integrates qpos after its sensor stage. mj_forward refreshes
        # gyro and orientation at the same final state as the encoder samples.
        mujoco.mj_forward(self.model, self.data)
        gravity = -self.data.xmat[self.trunk].reshape(3, 3)[2, :]
        return np.concatenate((self.data.sensordata[self.gyro:self.gyro + 3], gravity,
                               self.data.qpos[self.qpos], self.data.qvel[self.qvel])).astype(np.float32)

    def advance(self, targets: Targets) -> None:
        positions = np.asarray(targets.positions, dtype=float)
        if positions.shape != (15,) or not np.isfinite(positions).all() or np.max(abs(positions)) > math.pi + 1e-6:
            raise ValueError("invalid joint targets; physics was not advanced")
        if not 0 <= targets.gain <= 16_383:
            raise ValueError("invalid Dynamixel gain")
        self.servos.model.actuator.kp = float(targets.gain)
        self.delay.command = positions[self.to_actuator]
        for _ in range(4):
            self.delay.apply(self.servos)
            self.servos.update()
            mujoco.mj_step(self.model, self.data)
        if not np.isfinite(self.data.qpos).all() or not np.isfinite(self.data.qvel).all():
            raise ValueError("non-finite physics state")


class Reference:
    """Independent official ONNX inference on the exact inputs sent to Rust."""
    def __init__(self, model: Path):
        import onnxruntime as ort

        if hashlib.sha256(model.read_bytes()).hexdigest() != ONNX_SHA256:
            raise ValueError("reference ONNX must be the pinned official v10 model")
        options = ort.SessionOptions()
        options.intra_op_num_threads = options.inter_op_num_threads = 1
        options.graph_optimization_level = ort.GraphOptimizationLevel.ORT_DISABLE_ALL
        self.session = ort.InferenceSession(str(model), options, providers=["CPUExecutionProvider"])
        self.action = np.zeros(14, dtype=np.float32)
        self.previous = None

    def compare(self, sensors: np.ndarray, command: np.ndarray, actual: Targets) -> tuple[float, float]:
        obs = np.zeros(61, dtype=np.float32)
        obs[:6] = sensors[:6]
        obs[6:20] = (sensors[6:21] - HOME)[POLICY_JOINTS]
        obs[20:34] = sensors[21:36][POLICY_JOINTS]
        obs[34:48] = self.action
        obs[48:55] = command[:7]
        obs[57:60] = command[7:10]
        expected_action = self.session.run(["actions"], {"obs": obs[None, :]})[0][0]
        unbounded = HOME.astype(np.float64)
        unbounded[POLICY_JOINTS] += .9 * expected_action.astype(np.float64)
        if self.previous is not None:
            alpha = np.full(15, .7)
            alpha[5:9] = .5
            unbounded = alpha * unbounded + (1 - alpha) * self.previous
        targets = np.clip(unbounded, -math.pi, math.pi)
        targets[9] = math.radians(-5 + 35 * float(np.clip(command[10], 0, 1)))
        action_error = float(np.max(abs(expected_action - np.asarray(actual.raw_actions))))
        target_error = float(np.max(abs(targets - np.asarray(actual.positions))))
        # Feed the measured Rust history into the NEXT independent inference.
        # Letting ONNX feed its own outputs changes its next 61-D input and can
        # amplify rounding differences during gait initiation. Preserve the
        # pre-clamp filter anchor from the actual actions, using float32 steps.
        self.action = np.asarray(actual.raw_actions, dtype=np.float32)
        raw_target = HOME.copy()
        raw_target[POLICY_JOINTS] += np.float32(.9) * self.action
        if self.previous is not None:
            alpha = np.full(15, .7, dtype=np.float32)
            alpha[5:9] = .5
            raw_target = alpha * raw_target + (np.float32(1) - alpha) * self.previous
        self.previous = raw_target
        return action_error, target_error


def timing(values: list[float]) -> dict:
    return {"mean": float(np.mean(values)), "p95": float(np.percentile(values, 95)),
            "p99": float(np.percentile(values, 99)), "max": float(np.max(values))}


@contextlib.contextmanager
def release_wait(precise):
    if sys.platform != "darwin" or not precise:
        yield lambda deadline: time.sleep(max(0, deadline - time.perf_counter()))
        return

    import ctypes

    class Timebase(ctypes.Structure):
        _fields_ = [("numer", ctypes.c_uint32), ("denom", ctypes.c_uint32)]

    mach = ctypes.CDLL(None)
    mach.mach_timebase_info.argtypes = [ctypes.POINTER(Timebase)]
    mach.mach_timebase_info.restype = ctypes.c_int
    mach.mach_absolute_time.argtypes = []
    mach.mach_absolute_time.restype = ctypes.c_uint64
    mach.mach_wait_until.argtypes = [ctypes.c_uint64]
    mach.mach_wait_until.restype = ctypes.c_int
    mach.pthread_self.restype = ctypes.c_void_p
    mach.pthread_mach_thread_np.argtypes = [ctypes.c_void_p]
    mach.pthread_mach_thread_np.restype = ctypes.c_uint32
    mach.thread_policy_set.argtypes = [
        ctypes.c_uint32, ctypes.c_int, ctypes.POINTER(ctypes.c_int), ctypes.c_uint32,
    ]
    mach.thread_policy_set.restype = ctypes.c_int
    scale = Timebase()
    if mach.mach_timebase_info(ctypes.byref(scale)) or not scale.numer:
        raise OSError("mach_timebase_info failed")
    thread = mach.pthread_mach_thread_np(mach.pthread_self())

    def ticks(seconds):
        return math.ceil(seconds * 1e9 * scale.denom / scale.numer)

    # About 1–2 ms active host work per release; the remainder waits on USB.
    THREAD_TIME_CONSTRAINT_POLICY = 2
    THREAD_STANDARD_POLICY = 1
    constraints = (ctypes.c_int * 4)(ticks(PERIOD), ticks(.004), ticks(.008), 1)
    if mach.thread_policy_set(thread, THREAD_TIME_CONSTRAINT_POLICY, constraints, len(constraints)):
        raise OSError("THREAD_TIME_CONSTRAINT_POLICY failed")
    anchor_s = time.perf_counter()
    anchor_ticks = mach.mach_absolute_time()

    def wait(deadline):
        if mach.mach_wait_until(anchor_ticks + ticks(deadline - anchor_s)):
            raise OSError("mach_wait_until failed")

    try:
        yield wait
    finally:
        if mach.thread_policy_set(thread, THREAD_STANDARD_POLICY, None, 0):
            raise OSError("THREAD_STANDARD_POLICY failed")


class Releases:
    def __init__(self, first):
        self.next = first
        self.misses = 0
        self.skipped = 0

    def finish(self, completed):
        self.next += PERIOD
        if completed > self.next:
            missed = math.ceil((completed - self.next) / PERIOD)
            self.misses += 1
            self.skipped += missed
            self.next += missed * PERIOD


class KeyboardDrive:
    def __init__(self):
        self.velocity = (0.0, 0.0, 0.0)
        self.quit_requested = False

    def key(self, code: int) -> None:
        import glfw

        forward, _, yaw = self.velocity
        if code == glfw.KEY_UP:
            forward = .25
        elif code == glfw.KEY_DOWN:
            forward = -.18
        elif code == glfw.KEY_LEFT:
            yaw = .5
        elif code == glfw.KEY_RIGHT:
            yaw = -.5
        elif code == glfw.KEY_SPACE:
            forward, yaw = 0.0, 0.0
        elif code == glfw.KEY_Q:
            self.quit_requested = True
        else:
            return
        self.velocity = (forward, 0.0, yaw)


def run(args) -> dict:
    body = Body(args.upstream, args.seed)
    bluetooth = getattr(args, "ble", False)
    reference_after = getattr(args, "reference_after", False)
    reference = Reference(args.reference_onnx) if args.reference_onnx and not reference_after else None
    reference_frames = []
    link = None
    viewer = None
    keyboard = KeyboardDrive() if getattr(args, "keyboard", False) else None
    shown_velocity = None
    control_ms, exchange_ms, physics_ms, cycle_ms = [], [], [], []
    min_height, max_tilt, max_error, max_action_error = math.inf, 0.0, 0.0, 0.0
    previous_heading, heading_change = 0.0, 0.0
    trace = []
    started = time.perf_counter()
    first_release = last_release = None
    release = None

    def compare(step, sensors, command, targets):
        nonlocal max_action_error, max_error
        action_error, error = reference.compare(sensors, command, targets)
        max_action_error = max(max_action_error, action_error)
        max_error = max(max_error, error)
        if max(action_error, error) > 1e-4:
            raise ValueError(f"Rust/ONNX mismatch at step {step}: action={action_error:g}, target={error:g} rad")

    try:
        if args.viewer:
            from mujoco import viewer as viewer_module
            viewer = viewer_module.launch_passive(
                body.model, body.data,
                key_callback=keyboard.key if keyboard else None,
                show_left_ui=keyboard is None, show_right_ui=keyboard is None,
            )
            if keyboard:
                with viewer.lock():
                    viewer.cam.type = mujoco.mjtCamera.mjCAMERA_TRACKING
                    viewer.cam.trackbodyid = body.trunk
                    viewer.cam.distance = .85
                    viewer.cam.azimuth = 140
                    viewer.cam.elevation = -22
        # Window creation/imports must finish before the board starts its
        # bounded binary-console receive wait.
        link = ProcessLink(args.native) if args.native else SerialLink(
            args.port, args.timeout, bluetooth, getattr(args, "pairing_file", None),
        )
        session = Session(link, args.timeout)
        if keyboard:
            print("Microduck keyboard control ready", file=sys.stderr, flush=True)
        # The final sensor state is also the observation for the next step.
        sensors = body.sensors()
        with contextlib.ExitStack() as timing_scope:
            if args.pace:
                precise = args.port is not None and (keyboard is not None or not args.viewer)
                wait = timing_scope.enter_context(release_wait(precise))
                if reference_after and gc.isenabled():
                    gc.disable()
                    timing_scope.callback(gc.enable)
                release = Releases(time.perf_counter())
            for step in range(args.steps):
                if step != 0 and keyboard and keyboard.quit_requested:
                    break
                if release is not None and release.next > time.perf_counter():
                    wait(release.next)
                begin = time.perf_counter()
                if step == 0:
                    first_release = begin
                last_release = begin
                sensor_time = float(body.data.time)
                command = np.zeros(11, dtype=np.float32)
                if keyboard:
                    velocity = keyboard.velocity
                    command[:3] = velocity
                elif not bluetooth and step * PERIOD >= args.stand_seconds:
                    command[:3] = args.velocity
                before_exchange = time.perf_counter()
                targets = session.step(sensors, command)
                exchanged = time.perf_counter()
                body.advance(targets)
                after = body.sensors()
                completed = time.perf_counter()
                control_ms.append(targets.control_us / 1000)
                exchange_ms.append((exchanged - before_exchange) * 1000)
                physics_ms.append((completed - exchanged + before_exchange - begin) * 1000)
                height = float(body.data.qpos[body.trunk_qpos + 2])
                tilt = math.degrees(math.acos(float(np.clip(-after[5], -1, 1))))
                min_height, max_tilt = min(min_height, height), max(max_tilt, tilt)
                rotation = body.data.xmat[body.trunk].reshape(3, 3)
                heading = math.atan2(rotation[1, 0], rotation[0, 0])
                heading_change += math.atan2(math.sin(heading - previous_heading),
                                             math.cos(heading - previous_heading))
                previous_heading = heading
                if reference_after:
                    reference_frames.append((sensors, command, targets))
                elif reference is not None:
                    compare(step, sensors, command, targets)
                if args.trace:
                    trace.append({"step": step, "sensor_time_s": sensor_time,
                                  "applied_until_s": float(body.data.time),
                                  "sensors": sensors.tolist(), "command": command.tolist(),
                                  "targets": list(targets.positions), "raw_actions": list(targets.raw_actions),
                                  "control_us": targets.control_us,
                                  "exchange_ms": exchange_ms[-1], "physics_ms": physics_ms[-1],
                                  "trunk_position_m": body.data.qpos[body.trunk_qpos:body.trunk_qpos + 3].tolist()})
                sensors = after
                closed = viewer is not None and not viewer.is_running()
                if viewer is not None and not closed:
                    if keyboard and velocity != shown_velocity:
                        viewer.set_texts((
                            mujoco.mjtFontScale.mjFONTSCALE_100,
                            mujoco.mjtGridPos.mjGRID_BOTTOMLEFT,
                            "Up/Down move    Left/Right steer\nSpace stop    Q quit",
                            f"{velocity[0]:+.2f} m/s    {velocity[2]:+.2f} rad/s",
                        ))
                        shown_velocity = velocity
                    viewer.sync()
                completed = time.perf_counter()
                cycle_ms.append((completed - begin) * 1000)
                if release is not None:
                    release.finish(completed)
                if closed:
                    break
        session.stop()
        report = link.finish()
    finally:
        if viewer is not None:
            viewer.close()
        if link is not None:
            link.close()
    wall_seconds = time.perf_counter() - started
    if reference_after:
        reference = Reference(args.reference_onnx)
        for step, (sensors, command, targets) in enumerate(reference_frames):
            compare(step, sensors, command, targets)
    if args.trace:
        args.trace.parent.mkdir(parents=True, exist_ok=True)
        args.trace.write_text("".join(json.dumps(row) + "\n" for row in trace))
    return {
        "mode": "usb_processor_in_loop" if args.port else "native_software_in_loop",
        "clock": "lockstep; physics pauses while waiting for the controller",
        "microduck_rl_commit": UPSTREAM_COMMIT, "bam_commit": BAM_COMMIT,
        "mujoco_version": mujoco.__version__, "numpy_version": np.__version__,
        "seed": args.seed, "steps": len(control_ms), "simulated_seconds": float(body.data.time),
        "wall_seconds": wall_seconds, "requested_hz": 50,
        "physics_step_ms": 5, "actuator_delay_steps": [3, 6],
        "command_source": "ble" if bluetooth else "keyboard" if keyboard else "fixed",
        "command_velocity": None if bluetooth or keyboard else list(args.velocity),
        "keyboard": keyboard is not None, "stand_seconds": args.stand_seconds,
        "controller_ms": timing(control_ms), "exchange_ms": timing(exchange_ms),
        "physics_ms": timing(physics_ms), "cycle_ms": timing(cycle_ms),
        "cycles_over_20ms": sum(t > 20 for t in cycle_ms),
        "deadline_misses": release.misses if release is not None else None,
        "skipped_releases": release.skipped if release is not None else None,
        "actual_hz": ((len(control_ms) - 1) / (last_release - first_release)
                      if len(control_ms) > 1 else None),
        "reference_after": reference_after,
        "min_trunk_height_m": min_height, "max_tilt_deg": max_tilt,
        "final_trunk_position_m": body.data.qpos[body.trunk_qpos:body.trunk_qpos + 3].tolist(),
        "heading_change_rad": heading_change,
        "max_reference_action_error": max_action_error if reference is not None else None,
        "max_reference_target_error_rad": max_error if reference is not None else None,
        "device_report": report,
        "limits": "Simulation only. Lockstep pauses physics during each exchange.",
    }


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--upstream", type=Path, required=True, help="pinned microduck_rl checkout")
    source = parser.add_mutually_exclusive_group(required=True)
    source.add_argument("--native", type=Path, help="built NXRS microduck executable")
    source.add_argument("--port", help="CoreS3 USB serial port, with NSH ready")
    parser.add_argument("--steps", type=int, default=1500)
    parser.add_argument("--seed", type=int, default=1)
    parser.add_argument("--timeout", type=float, default=3, help="transport timeout; not the 20ms control budget")
    parser.add_argument("--velocity", type=float, nargs=3, default=(0, 0, 0), metavar=("VX", "VY", "WZ"))
    parser.add_argument("--stand-seconds", type=float, default=2, help="stand before applying the velocity command")
    parser.add_argument("--viewer", action="store_true", help="show MuJoCo (on macOS launch with mjpython)")
    parser.add_argument("--keyboard", action="store_true",
                        help="open the paced viewer with arrow-key driving, Space to stop and Q to quit")
    parser.add_argument("--ble", action="store_true", help="receive authenticated command replies over BLE")
    parser.add_argument("--pairing-file", type=Path, help="new private local key file for the BLE sender")
    parser.add_argument("--pace", action="store_true", help="schedule exchanges on absolute 50 Hz releases and skip expired slots")
    parser.add_argument("--strict-realtime", action="store_true", help="fail if any complete host cycle (including optional viewer/reference work) exceeds 20 ms")
    parser.add_argument("--reference-onnx", type=Path, help="compare every Rust target with independent ONNX inference")
    parser.add_argument("--reference-after", action="store_true",
                        help="compare stored samples after timing; requires a headless paced run")
    parser.add_argument("--output", type=Path, help="save JSON summary, including firmware report")
    parser.add_argument("--trace", type=Path, help="save sensors/commands/targets as JSON Lines after the run")
    args = parser.parse_args()
    if args.ble != (args.pairing_file is not None):
        parser.error("--ble and --pairing-file must be supplied together")
    if args.ble and (args.native or args.keyboard or args.reference_onnx or args.trace):
        parser.error("--ble requires a USB port and external commands, without keyboard, ONNX comparison or trace")
    if args.keyboard:
        args.viewer = args.pace = True
    if not 1 <= args.steps <= 1_000_000 or not math.isfinite(args.timeout) or args.timeout <= 0:
        parser.error("steps must be 1..1000000 and timeout must be positive")
    if not all(math.isfinite(v) for v in (*args.velocity, args.stand_seconds)) or args.stand_seconds < 0:
        parser.error("commands must be finite and stand-seconds must be nonnegative")
    if args.reference_after and (
        not args.pace or args.reference_onnx is None or args.viewer or args.steps > 6000
    ):
        parser.error("--reference-after requires --pace, --reference-onnx, a headless run and at most 6000 steps")
    result = run(args)
    text = json.dumps(result, indent=2) + "\n"
    if args.output:
        args.output.parent.mkdir(parents=True, exist_ok=True)
        args.output.write_text(text)
    print(text, end="")
    if args.strict_realtime and (result["deadline_misses"] or result["cycles_over_20ms"]):
        raise SystemExit("Measured 20 ms budget exceeded; trajectory correctness is a separate result")


if __name__ == "__main__":
    main()
