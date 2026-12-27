"""Verify that the published SIM image is tied to the build's recorded input."""
import hashlib
import importlib.util
import json
from pathlib import Path
import tempfile
import unittest

from website.tracker_demo import write_mapbox_config

ROOT = Path(__file__).resolve().parents[2]
SPEC = importlib.util.spec_from_file_location(
    "tracker_sim_package", ROOT / "tests/browser/tracker-demo/sim/package.py")
PACKAGE = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(PACKAGE)
CADENCE_SPEC = importlib.util.spec_from_file_location(
    "position_cadence", ROOT / "tests/browser/tracker-demo/sim/position_cadence.py")
CADENCE = importlib.util.module_from_spec(CADENCE_SPEC)
CADENCE_SPEC.loader.exec_module(CADENCE)


class TrackerSimPackageTests(unittest.TestCase):
    def test_recording_must_match_build_receipt_and_still_be_unchanged(self):
        with tempfile.TemporaryDirectory() as directory:
            build = Path(directory)
            recording = build / "recording.bin"
            recording.write_bytes(b"recorded samples")
            digest = hashlib.sha256(recording.read_bytes()).hexdigest()
            receipt = {
                "target": "wasm32-nuttx-sim", "profile": "nuttx-wasm-tracker-qualification",
                "cli_overlays": [str(build / "recording.toml")],
                "data": {"playback": {"dataset": "recording.bin"}},
                "dependencies": [{"path": str(recording.resolve()), "sha256": digest}],
            }
            (build / "resolved-profile.json").write_text(json.dumps(receipt))
            firmware = build / "nuttx"
            self.assertEqual(PACKAGE.recording_digest(firmware, digest), digest)
            with self.assertRaisesRegex(ValueError, "does not match"):
                PACKAGE.recording_digest(firmware, "0" * 64)
            recording.write_bytes(b"changed")
            with self.assertRaisesRegex(ValueError, "changed after"):
                PACKAGE.recording_digest(firmware, digest)


class TrackerMapboxTests(unittest.TestCase):
    def test_only_public_token_can_be_published(self):
        with tempfile.TemporaryDirectory() as directory:
            destination = Path(directory)
            write_mapbox_config(destination)
            self.assertEqual(json.loads((destination / 'mapbox-config.json').read_text()), {'token': ''})
            write_mapbox_config(destination, 'pk.example.public')
            self.assertEqual(json.loads((destination / 'mapbox-config.json').read_text()), {'token': 'pk.example.public'})
            with self.assertRaisesRegex(ValueError, 'public token'):
                write_mapbox_config(destination, 'sk.example.private')


class PositionCadenceTests(unittest.TestCase):
    def test_latest_sampling_can_coalesce_epochs(self):
        epochs = [(50 + i * 100, (i - (i % 4 == 2)) * 100_500) for i in range(150)]
        rate, distinct_rate = CADENCE.check_position_cadence(epochs, 0, 15_000)
        self.assertEqual(rate, 10)
        self.assertGreaterEqual(distinct_rate, 7)
        self.assertLess(distinct_rate, 8)

    def test_rejects_slow_source_and_freeze_at_window_end(self):
        slow = [(50 + i * 100, (i // 2) * 200_000) for i in range(150)]
        frozen = [(50 + i * 100, min(i, 143) * 100_000) for i in range(150)]
        for epochs, reason in ((slow, "distinct position rate"), (frozen, "largest distinct wall interval")):
            with self.subTest(reason=reason), self.assertRaisesRegex(AssertionError, reason):
                CADENCE.check_position_cadence(epochs, 0, 15_000)
