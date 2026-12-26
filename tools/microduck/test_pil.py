"""PIL framing, simulator mapping, and native closed-loop regression tests.

MICRODUCK_RL selects the pinned upstream checkout. MICRODUCK_NATIVE selects
the built Rust binary; MICRODUCK_ONNX selects the exact official model for the
independent reference. Missing integration inputs are reported as skipped tests.
"""
from __future__ import annotations

import argparse
import math
import os
from pathlib import Path
import struct
import stat
import tempfile
import select
import subprocess
import threading
import time
import unittest
from unittest.mock import patch

import mujoco
import numpy as np

import pil


class BytesLink:
    def __init__(self, data: bytes):
        self.data = data
        self.written = bytearray()

    def read(self, count: int, deadline: float) -> bytes:
        if not self.data:
            raise EOFError("truncated response")
        result, self.data = self.data[:min(count, 3)], self.data[min(count, 3):]
        return result

    def write(self, data: bytes, deadline: float) -> None:
        self.written.extend(data)


class PairingFileTests(unittest.TestCase):
    def test_private_key_file_has_single_owner_and_is_removed(self):
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / "pairing.key"
            key = bytes(range(32))
            pairing = pil.PairingFile(path, key)
            try:
                self.assertEqual(path.read_bytes(), key)
                self.assertEqual(stat.S_IMODE(path.stat().st_mode), 0o600)
                with self.assertRaises(FileExistsError):
                    pil.PairingFile(path, bytes([1] * 32))
                self.assertEqual(path.read_bytes(), key)
            finally:
                pairing.close()
            self.assertFalse(path.exists())

    @unittest.skipUnless(os.name == "posix", "PTY requires a POSIX host")
    def test_secure_serial_key_is_read_before_binary_frames(self):
        import pty
        import tty

        master, slave = pty.openpty()
        tty.setraw(master)
        key = bytes(range(32))
        failures = []

        def shell():
            try:
                def read_line():
                    data = bytearray()
                    deadline = time.perf_counter() + 3
                    while not data.endswith(b"\n"):
                        remaining = deadline - time.perf_counter()
                        if remaining <= 0 or not select.select([master], [], [], remaining)[0]:
                            raise TimeoutError("test console wait")
                        data.extend(os.read(master, 1))
                    return bytes(data)
                self.assertEqual(read_line(), b"\n")
                os.write(master, b"nsh> ")
                self.assertEqual(read_line(), b"microduck_pil --ble\n")
                os.write(master, b"microduck PIL secure BLE ready\n" + key + b"data")
            except BaseException as error:
                failures.append(error)

        owner = threading.Thread(target=shell)
        owner.start()
        link = None
        try:
            with tempfile.TemporaryDirectory() as directory:
                path = Path(directory) / "pairing.key"
                try:
                    link = pil.SerialLink(os.ttyname(slave), 2, True, path)
                    self.assertEqual(path.read_bytes(), key)
                    self.assertEqual(pil.read_exact(link, 4, time.perf_counter() + 2), b"data")
                finally:
                    if link is not None:
                        link.close()
                self.assertFalse(path.exists())
        finally:
            owner.join(timeout=4)
            os.close(master)
            os.close(slave)
        self.assertFalse(owner.is_alive())
        if failures:
            raise failures[0]


class KeyboardDriveTests(unittest.TestCase):
    def test_keyboard_sets_independent_axes_and_stops(self):
        import glfw

        drive = pil.KeyboardDrive()
        for key in "WASD":
            drive.key(ord(key))
        self.assertEqual(drive.velocity, (0, 0, 0))
        for key in (glfw.KEY_UP, glfw.KEY_LEFT, glfw.KEY_LEFT):
            drive.key(key)
        self.assertEqual(drive.velocity, (.25, 0, .5))
        for key in (glfw.KEY_DOWN, glfw.KEY_RIGHT):
            drive.key(key)
        self.assertEqual(drive.velocity, (-.18, 0, -.5))
        drive.key(glfw.KEY_SPACE)
        self.assertEqual(drive.velocity, (0, 0, 0))
        drive.key(glfw.KEY_Q)
        self.assertTrue(drive.quit_requested)


class ReleaseTests(unittest.TestCase):
    def test_late_completion_skips_slots_without_a_catch_up_burst(self):
        releases = pil.Releases(1.0)
        releases.finish(1.013)
        self.assertAlmostEqual(releases.next, 1.02)
        releases.finish(1.065)
        self.assertAlmostEqual(releases.next, 1.08)
        self.assertEqual((releases.misses, releases.skipped), (1, 2))
        releases.finish(1.093)
        self.assertAlmostEqual(releases.next, 1.10)
        self.assertEqual((releases.misses, releases.skipped), (1, 2))


class WireTests(unittest.TestCase):
    def test_little_endian_header_and_fragmented_response(self):
        packet = pil.frame(1, 0x12345678, 0)
        self.assertEqual(packet[:16], bytes.fromhex("4d445031010000007856341200000000"))
        self.assertEqual(pil.read_frame(BytesLink(packet), time.perf_counter() + 1),
                         (1, 0x12345678, 0, b""))

    def test_crc_length_and_truncation_are_rejected(self):
        original = pil.frame(2, 1, 3, bytes(pil.INPUT.size))
        damaged = bytearray(original)
        damaged[30] ^= 1
        with self.assertRaisesRegex(ValueError, "CRC"):
            pil.read_frame(BytesLink(damaged), time.perf_counter() + 1)
        oversized = pil.HEADER.pack(b"MDP1", 2, 0, 0xFFFF, 1, 3)
        with self.assertRaisesRegex(ValueError, "header"):
            pil.read_frame(BytesLink(oversized), time.perf_counter() + 1)
        with self.assertRaises(EOFError):
            pil.read_frame(BytesLink(original[:-1]), time.perf_counter() + 1)

    def test_old_session_and_wrong_sequence_are_not_accepted(self):
        reply = pil.REPLY.pack(0, 123, 200, 0, *([0.] * 29))
        for wrong_session, wrong_step in ((99, 0), (1, 1)):
            with self.subTest(session=wrong_session, step=wrong_step):
                link = BytesLink(pil.frame(0x81, wrong_session, wrong_step, reply))
                with patch("pil.secrets.randbelow", return_value=0):
                    with self.assertRaisesRegex(ValueError, "in-flight"):
                        pil.Session(link, 1)


UPSTREAM = os.environ.get("MICRODUCK_RL")
NATIVE = os.environ.get("MICRODUCK_NATIVE")
ONNX = os.environ.get("MICRODUCK_ONNX")


@unittest.skipUnless(UPSTREAM, "set MICRODUCK_RL for the official MuJoCo body")
class BodyTests(unittest.TestCase):
    def setUp(self):
        self.body = pil.Body(Path(UPSTREAM), seed=1)

    def test_named_joint_and_body_sensor_mapping(self):
        body = self.body
        positions = np.linspace(-.2, .2, 15)
        velocities = np.linspace(-.5, .5, 15)
        body.data.qpos[body.qpos] = positions
        body.data.qvel[body.qvel] = velocities
        # +90deg roll: world-down points to body -Y, independent of yaw.
        root = body.trunk_qpos
        body.data.qpos[root + 3:root + 7] = [math.sqrt(.5), math.sqrt(.5), 0, 0]
        angular = int(body.model.joint("trunk_base_freejoint").dofadr[0]) + 3
        body.data.qvel[angular:angular + 3] = [1, 2, 3]
        sensors = body.sensors()
        np.testing.assert_allclose(sensors[:3], [1, 2, 3], atol=1e-6)
        np.testing.assert_allclose(sensors[3:6], [0, -1, 0], atol=1e-6)
        np.testing.assert_allclose(sensors[6:21], positions, atol=1e-7)
        np.testing.assert_allclose(sensors[21:36], velocities, atol=1e-7)

    def test_invalid_target_does_not_advance_physics(self):
        positions = pil.HOME.copy()
        positions[0] = np.nan
        before = self.body.data.qpos.copy()
        with self.assertRaisesRegex(ValueError, "targets"):
            self.body.advance(pil.Targets(0, 200, 0, tuple(positions)))
        self.assertEqual(self.body.data.time, 0)
        np.testing.assert_array_equal(self.body.data.qpos, before)

    def test_seeded_bam_steps_are_repeatable_and_twenty_ms(self):
        other = pil.Body(Path(UPSTREAM), seed=1)
        for i in range(10):
            targets = pil.HOME.copy()
            targets[2] += .02 * math.sin(i)
            values = pil.Targets(0, 200, 0, tuple(targets))
            self.body.advance(values)
            other.advance(values)
        self.assertAlmostEqual(self.body.data.time, .2)
        np.testing.assert_array_equal(self.body.data.qpos, other.data.qpos)
        self.assertGreater(np.linalg.norm(self.body.data.qvel), .01)


@unittest.skipUnless(NATIVE, "set MICRODUCK_NATIVE for the actual Rust wire server")
class NativeWireTests(unittest.TestCase):
    def test_replay_conflicting_duplicate_and_continued_progress(self):
        link = pil.ProcessLink(Path(NATIVE))
        try:
            session = pil.Session(link, 2)
            sensors = np.r_[np.zeros(3), [0, 0, -1], pil.HOME, np.zeros(15)].astype(np.float32)
            command = np.zeros(11, dtype=np.float32)
            first = session.step(sensors, command)
            cached = session.exchange(2, 0, pil.INPUT.pack(*sensors, *command))
            self.assertEqual(cached, first)
            different = command.copy()
            different[0] = .25
            with self.assertRaisesRegex(ValueError, "conflicting_duplicate"):
                session.exchange(2, 0, pil.INPUT.pack(*sensors, *different))
            second = session.step(sensors, different)
            self.assertEqual(second.gain, 200)
            self.assertTrue(np.isfinite(second.positions).all())
            session.stop()
            link.finish()
        finally:
            link.close()

    @unittest.skipUnless(hasattr(os, "openpty"), "PTY console test requires POSIX")
    def test_serial_launch_binary_exchange_and_shell_return(self):
        master, slave = os.openpty()
        failures = []

        def read_line():
            data = bytearray()
            deadline = time.perf_counter() + 3
            while not data.endswith(b"\n"):
                remaining = deadline - time.perf_counter()
                if remaining <= 0 or not select.select([master], [], [], remaining)[0]:
                    raise TimeoutError("test NSH command timeout")
                data.extend(os.read(master, 1))
            return bytes(data)

        def shell():
            process = None
            try:
                self.assertEqual(read_line(), b"\n")
                os.write(master, b"nsh> ")
                self.assertEqual(read_line(), b"microduck_pil\n")
                process = subprocess.Popen([str(Path(NATIVE).resolve()), "--stdio"],
                                           stdin=master, stdout=master, stderr=master)
                os.write(master, b"microduck PIL ready\n")
                self.assertEqual(process.wait(timeout=3), 0)
                os.write(master, b"nsh> ")
            except BaseException as error:
                failures.append(error)
                if process is not None and process.poll() is None:
                    process.kill()
                    process.wait()

        thread = threading.Thread(target=shell)
        thread.start()
        link = None
        try:
            link = pil.SerialLink(os.ttyname(slave), timeout=2)
            session = pil.Session(link, 2)
            sensors = np.r_[np.zeros(3), [0, 0, -1], pil.HOME, np.zeros(15)].astype(np.float32)
            # These bytes include LF, CR and ETX inside an ordinary finite float.
            # A line-disciplined or echoing serial path corrupts this request.
            sensors[6] = struct.unpack("<f", bytes.fromhex("0a0d033f"))[0]
            self.assertEqual(session.step(sensors, np.zeros(11)).gain, 200)
            session.stop()
            self.assertIn("MICRODUCK_PIL steps=1", link.finish())
        finally:
            if link is not None:
                link.close()
            thread.join(timeout=4)
            os.close(master)
            os.close(slave)
        self.assertFalse(thread.is_alive(), "test shell did not finish")
        if failures:
            raise failures[0]


@unittest.skipUnless(UPSTREAM and NATIVE and ONNX,
                     "set MICRODUCK_RL, MICRODUCK_NATIVE and MICRODUCK_ONNX for closed-loop checks")
class ClosedLoopTests(unittest.TestCase):
    def simulate(self, velocity, steps):
        return pil.run(argparse.Namespace(
            upstream=Path(UPSTREAM), native=Path(NATIVE), port=None, timeout=2,
            seed=1, viewer=False, steps=steps, velocity=velocity, stand_seconds=2,
            reference_onnx=Path(ONNX), trace=None, pace=False,
        ))

    def test_standing_with_independent_reference(self):
        result = self.simulate((0, 0, 0), 500)
        self.assertAlmostEqual(result["simulated_seconds"], 10)
        self.assertGreater(result["actual_hz"], 0)
        self.assertIsNone(result["skipped_releases"])
        self.assertLess(result["max_reference_target_error_rad"], 1e-4)
        self.assertLess(result["max_reference_action_error"], 1e-4)
        # Generous regression limits around the pinned model's ~115mm trunk
        # height. A fallen body must not pass merely because it is finite.
        self.assertGreater(result["min_trunk_height_m"], .10)
        self.assertLess(result["max_tilt_deg"], 15)

    def test_forward_walk_moves_and_stays_upright(self):
        result = self.simulate((.25, 0, 0), 1000)
        self.assertAlmostEqual(result["simulated_seconds"], 20)
        self.assertLess(result["max_reference_target_error_rad"], 1e-4)
        self.assertLess(result["max_reference_action_error"], 1e-4)
        self.assertGreater(result["min_trunk_height_m"], .10)
        self.assertLess(result["max_tilt_deg"], 20)
        self.assertGreater(result["final_trunk_position_m"][0], .5)

    def test_forward_turn_changes_heading_and_stays_upright(self):
        result = self.simulate((.25, 0, .5), 1000)
        self.assertAlmostEqual(result["simulated_seconds"], 20)
        self.assertLess(result["max_reference_target_error_rad"], 1e-4)
        self.assertLess(result["max_reference_action_error"], 1e-4)
        self.assertGreater(result["min_trunk_height_m"], .10)
        self.assertLess(result["max_tilt_deg"], 20)
        self.assertGreater(result["heading_change_rad"], .5)


if __name__ == "__main__":
    unittest.main()
