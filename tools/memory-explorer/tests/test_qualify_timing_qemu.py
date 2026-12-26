"""Timing evidence admission checks; real emulator observations are separate."""

import io
import json
import os
from pathlib import Path
from tempfile import TemporaryDirectory
from types import SimpleNamespace
import unittest
from unittest.mock import Mock, patch

from qualify_timing_qemu import acquisition_bridge_evidence, evidence, run


CAPTURE = """NXRS_TIMING_CLOCK frequency_hz=20000000 before=10 after=200000
NXRS_NOTE_BEGIN schema=1 source=nuttx-noteram-ascii clock=test-counter cpus=1 mode=0 notes_lost=0
worker-4 [0] 1.100000000: tracing_mark_write: B|4|work
worker-4 [0] 1.100000050: sched_switch: prev_pid=0 ==> next_pid=4
worker-4 [0] 1.100000100: irq_handler_entry: irq=15
worker-4 [0] 1.100000200: irq_handler_exit: irq=15
worker-4 [0] 1.100000300: tracing_mark_write: E|4|work
NXRS_NOTE_END schema=1 mode=0 notes_lost=0 complete=1
NXRS_TIMING_WITNESS PASS rounds=4
"""


@unittest.skipUnless(os.name == "posix", "The native timing runner requires a POSIX host")
class NativeTimingCompletion(unittest.TestCase):
    @staticmethod
    def complete_capture():
        rows = []
        for round_ in range(4):
            for offset, edge, name in ((0, "I", "wake"), (1, "B", "drain"), (9, "E", "drain")):
                nanos = 100_000_400 + round_ * 20 + offset
                rows.append(f"worker-4 [0] 1.{nanos:09d}: tracing_mark_write: {edge}|4|imu/qemu-fixture/{name}")
        return CAPTURE.replace("NXRS_NOTE_END", "\n".join(rows) + "\nNXRS_NOTE_END").replace(
            "NXRS_TIMING_WITNESS", "NXRS_ACQUISITION_BRIDGE rounds=4 disabled_probes=2\nNXRS_TIMING_WITNESS",
        ).encode("ascii")

    def exercise_run(self, chunks, error=None):
        boot = b"NuttShell (NSH)\r\nnsh> \x1b[K"
        expected = boot + b"".join(chunks)
        incoming = [boot, *chunks]
        process = Mock(pid=42)
        process.stdin = io.BytesIO()
        with (
            TemporaryDirectory() as temporary,
            patch("qualify_timing_qemu.subprocess.Popen", return_value=process),
            patch("qualify_timing_qemu.subprocess.check_output", return_value="QEMU test fixture\n"),
            patch("qualify_timing_qemu.select.select",
                  side_effect=lambda *_: ([process.stdout] if incoming else [], [], [])),
            patch("qualify_timing_qemu.os.read", side_effect=lambda *_: incoming.pop(0)),
            patch("qualify_timing_qemu.time.monotonic", side_effect=range(120)),
            patch("qualify_timing_qemu.time.sleep"),
            patch("qualify_timing_qemu.os.killpg") as killpg,
            patch("builtins.print"),
        ):
            directory = Path(temporary)
            qemu, image, config = (directory / name for name in ("qemu", "nuttx", "resolved.config"))
            qemu.touch()
            image.touch()
            config.write_text("CONFIG_EXAMPLES_MEMORY_TIMING=y\n"
                              "CONFIG_DRIVERS_NOTERAM_DEFAULT_NOOVERWRITE=y\n"
                              "CONFIG_ARCH_BOARD_MPS2_AN521=y\n")
            output = directory / "capture"
            args = SimpleNamespace(qemu=qemu, image=image, config=config, output=output, timeout=60)
            if error is None:
                run(args)
                report = json.loads((output / "report.json").read_text())
                self.assertTrue(report["complete"])
                self.assertEqual(report["acquisition_trace_bridge"]["drain_scopes"], 4)
            else:
                exception, message = error
                with self.assertRaisesRegex(exception, message):
                    run(args)
                self.assertFalse((output / "report.json").exists())
            self.assertEqual((output / "console.log").read_bytes(), expected)
            self.assertEqual(process.stdin.getvalue(), b"memory_timing\n")
            self.assertEqual(incoming, [])
            killpg.assert_called_once_with(process.pid, 9)
            process.wait.assert_called_once_with(timeout=5)

    def test_plain_coalesced_and_fragmented_prompts_preserve_received_bytes(self):
        capture = b"\r\n" + self.complete_capture()
        for chunks in (
            [capture + b"nsh>"],
            [capture + b"nsh> "],
            [capture + b"nsh> \x1b[K"],
            [capture + b"nsh> \x1b[K\r\n"],
            [capture + b"ns", b"h> \x1b", b"[", b"K"],
        ):
            with self.subTest(chunks=chunks):
                self.exercise_run(chunks)

    def test_incomplete_or_unsupported_prompts_reach_the_unchanged_deadline(self):
        for ending in (b"", b"nsh", b"not-nsh>", b"nsh> \x1b", b"nsh> \x1b[",
                       b"nsh> \x1b[2K", b"nsh> \x1b[Kmore output", b"nsh> memory_timing"):
            with self.subTest(ending=ending):
                self.exercise_run(
                    [b"\r\n" + self.complete_capture() + ending],
                    (TimeoutError, "QEMU timing qualification exceeded its deadline"),
                )

    def test_prompt_without_a_native_witness_does_not_complete(self):
        self.exercise_run(
            [b"\r\nnsh> \x1b[K"],
            (TimeoutError, "QEMU timing qualification exceeded its deadline"),
        )

    def test_completed_prompt_keeps_native_evidence_gates(self):
        for before, after, message in (
            (b"WITNESS PASS", b"WITNESS FAIL", "native target timing witness did not pass"),
            (b"complete=1", b"complete=0", "capture is incomplete"),
            (b"disabled_probes=2", b"disabled_probes=0", "Missing acquisition bridge execution receipt"),
        ):
            with self.subTest(after=after):
                self.exercise_run(
                    [b"\r\n" + self.complete_capture().replace(before, after) + b"nsh> \x1b[K"],
                    (RuntimeError, message),
                )


class TimingEvidenceChecks(unittest.TestCase):
    def test_monotonic_native_framing_is_admitted(self):
        result = evidence(CAPTURE.encode())
        self.assertTrue(result["monotonic_records"])
        self.assertEqual(result["last_record_ns"] - result["first_record_ns"], 300)
        self.assertEqual(result["lost_records"], 0)

    def test_clock_probe_does_not_hide_backward_irq_timestamps(self):
        capture = CAPTURE.replace("1.100000100", "1.100000025")
        with self.assertRaisesRegex(RuntimeError, "ran backward"):
            evidence(capture.encode())

    def test_constant_note_timestamps_are_not_timing_evidence(self):
        capture = CAPTURE
        for suffix in ("050", "100", "200", "300"):
            capture = capture.replace("1.100000" + suffix, "1.100000000")
        with self.assertRaisesRegex(RuntimeError, "did not advance"):
            evidence(capture.encode())

    def test_overflow_rejects_complete_dump_and_pass_marker(self):
        capture = CAPTURE.replace("mode=0 notes_lost=0", "mode=2 notes_lost=1")
        with self.assertRaisesRegex(RuntimeError, "no-overwrite/no-overflow"):
            evidence(capture.encode())

    def test_truncated_dump_rejects_pass_marker(self):
        with self.assertRaisesRegex(RuntimeError, "incomplete"):
            evidence(CAPTURE.replace("complete=1", "complete=0").encode())

    def test_malformed_note_inside_frame_is_rejected(self):
        capture = CAPTURE.replace("worker-4 [0] 1.100000200", "truncated record")
        with self.assertRaisesRegex(RuntimeError, "Malformed"):
            evidence(capture.encode())


class AcquisitionBridgeChecks(unittest.TestCase):
    @staticmethod
    def capture():
        rows = ["NXRS_NOTE_BEGIN schema=1"]
        for round_ in range(4):
            base = 100 + round_ * 20
            for offset, edge, name in [(0, "I", "wake"), (1, "B", "drain"), (9, "E", "drain")]:
                rows.append(f"worker-4 [0] 1.{base+offset:09d}: tracing_mark_write: {edge}|4|imu/qemu-fixture/{name}")
        rows.extend(["NXRS_NOTE_END schema=1", "NXRS_ACQUISITION_BRIDGE rounds=4 disabled_probes=2"])
        return "\n".join(rows) + "\n"

    def test_four_observed_scopes_and_wakes_are_required(self):
        for newline in ["\n", "\r\n"]:
            with self.subTest(newline=newline):
                result = acquisition_bridge_evidence(self.capture().replace("\n", newline).encode())
                self.assertEqual(result["drain_scopes"], 4)
                self.assertEqual(result["wake_instants"], 4)
                self.assertTrue(result["disabled_markers_absent"])

    def test_disabled_bridge_emission_is_rejected(self):
        for label in ["bridge/disabled-before-start", "bridge/disabled-after-stop"]:
            text = self.capture().replace("NXRS_NOTE_END", f"worker-4 [0] 1.000000200: tracing_mark_write: I|4|{label}\nNXRS_NOTE_END")
            with self.subTest(label=label), self.assertRaisesRegex(RuntimeError, "tracing was disabled"):
                acquisition_bridge_evidence(text.encode())

    def test_missing_wake_or_wrong_task_does_not_qualify_bridge(self):
        original = self.capture()
        missing = original.replace("worker-4 [0] 1.000000100: tracing_mark_write: I|4|imu/qemu-fixture/wake\n", "")
        with self.assertRaisesRegex(RuntimeError, "four wake/begin/end"):
            acquisition_bridge_evidence(missing.encode())
        mismatch = original.replace("B|4|", "B|5|", 1)
        with self.assertRaisesRegex(RuntimeError, "task or source-clock"):
            acquisition_bridge_evidence(mismatch.encode())

    def test_execution_receipt_is_required_in_addition_to_absent_disabled_notes(self):
        with self.assertRaisesRegex(RuntimeError, "execution receipt"):
            acquisition_bridge_evidence(self.capture().replace("disabled_probes=2", "disabled_probes=0").encode())


if __name__ == "__main__":
    unittest.main()
