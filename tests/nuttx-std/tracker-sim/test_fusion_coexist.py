"""Independent controls for measured playback export admission."""
import hashlib
from pathlib import Path
import struct
import tempfile
from types import SimpleNamespace
import unittest

from fusion_coexist import Export, Recording


class PlaybackExportTests(unittest.TestCase):
    def setUp(self):
        self.directory = tempfile.TemporaryDirectory()
        self.addCleanup(self.directory.cleanup)
        path = Path(self.directory.name) / 'fixture.bin'
        imus = b''.join(struct.pack('<I6f', tick, 1, 2, 3, 4, 5, 6)
                       for tick in (0, 10_000, 20_000))
        gnss = struct.pack('<I3d9f', 0, 43.0, -79.0, 100.0, 3, 4, 0, 1, 1, 1, 1, 1, 1)
        binary = bytes(64) + imus + gnss
        path.write_bytes(binary)
        metadata = {'output': {'sha256': hashlib.sha256(binary).hexdigest(), 'bytes': len(binary),
                               'header_bytes': 64, 'imu_record_bytes': 28},
                    'streams': {'imu': {'rows': 3}, 'gnss': {'rows': 1}},
                    'time': {'duration_us': 10_000_000, 'imu_period_us': 10_000},
                    'gnss_gaps': [{'previous_relative_us': 0, 'next_relative_us': 20_000, 'gap_us': 20_000}]}
        self.recording = Recording(metadata, path)

    def test_exact_source_values_timestamps_and_sequences(self):
        export = Export(self.recording, 1_000_000)
        imu = (4, 5, 6, 1, 2, 3)
        export.batch([(1, 1, 1000, None, imu), (2, 1, 1000, None, imu),
                      (3, 1, 1000, None, (43.0, -79.0, 5.0))])
        with self.assertRaises(AssertionError):
            export.batch([(1, 3, 1020, None, imu)])
        with self.assertRaises(AssertionError):
            export.batch([(1, 2, 1009, None, imu)])
        with self.assertRaises(AssertionError):
            export.batch([(1, 2, 1010, None, (4, 5, 6, 1, 2, 4))])
        export.batch([(1, 2, 1010, None, imu), (1, 3, 1020, None, imu),
                      (2, 2, 1010, None, imu), (2, 3, 1020, None, imu)])
        self.assertTrue(export.complete())
        self.assertEqual(export.count, [3, 3, 1])

    def test_lag_measures_pending_fix_age_across_recorded_outage(self):
        recording = SimpleNamespace(rows=([], [], [(0,), (59_000_000,), (65_000_000,)]))
        export = Export(recording, 1_000_000)
        export.latest[2] = (1, 1000)
        snapshot = {'imu': [{'state': 'stale'}] * 2,
                    'gnss': {'state': 'live', 'received_ms': 60_000}}
        # The fresh dashboard fix may arrive before its matching BLE batch.
        export.lag(snapshot)
        self.assertEqual(export.max_lag[2], 0)
        # A real pending fix is too old if the following fix has already arrived.
        snapshot['gnss']['received_ms'] = 66_000
        with self.assertRaises(AssertionError):
            export.lag(snapshot)
        export.latest[2] = (2, 60_000)
        export.lag(snapshot)


if __name__ == '__main__':
    unittest.main()
