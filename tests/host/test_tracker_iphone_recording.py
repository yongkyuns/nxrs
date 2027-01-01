"""The FOTA disconnect must precede the lossless post-update recording."""
import importlib.util
import json
from pathlib import Path
import tempfile
import unittest


fixture = Path(__file__).resolve().parents[1] / "nuttx-std/tracker-radio-replay/iphone.py"
spec = importlib.util.spec_from_file_location("iphone_qualification", fixture)
iphone = importlib.util.module_from_spec(spec)
spec.loader.exec_module(iphone)


class FirmwareRecordingTests(unittest.TestCase):
    def test_prior_reconnections_do_not_hide_recording_interruptions(self):
        status = {"complete": True, "interruptions": 5,
                  "streams": [{"received": 1, "missed": 0}] * 3}
        rows = [{"type": kind, "source": source, "sequence": 1}
                for kind, source in [("imu", "imu_primary"), ("imu", "imu_secondary"), ("gnss", "gnss")]]
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / "recording.ndjson"

            def write(records):
                path.write_text("\n".join(json.dumps(row) for row in
                                          records + [{"type": "end", "complete": True}]))

            write(rows)
            self.assertFalse(iphone.verify_recording(path, status))
            self.assertTrue(iphone.verify_recording(path, status, allow_prior_interruptions=True))
            write(rows + [{"type": "interruption"}, {"type": "resume"}])
            self.assertFalse(iphone.verify_recording(path, status, allow_prior_interruptions=True))
            write([dict(rows[0], missed_before=1)] + rows[1:])
            self.assertFalse(iphone.verify_recording(path, status, allow_prior_interruptions=True))
