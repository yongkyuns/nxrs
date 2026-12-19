"""Qualify the fixed playback file against independent recorded-input fixtures."""

import csv
import gzip
import hashlib
import importlib.util
import json
from pathlib import Path
import struct
import subprocess
import sys
import tempfile
import tomllib
import tracemalloc
import unittest


ROOT = Path(__file__).resolve().parents[2]
SCRIPT = ROOT / "tools/prepare-sensor-playback.py"
SPEC = importlib.util.spec_from_file_location("prepare_sensor_playback", SCRIPT)
PLAYBACK = importlib.util.module_from_spec(SPEC)
sys.modules[SPEC.name] = PLAYBACK
SPEC.loader.exec_module(PLAYBACK)

IMU_HEADER = "t_s,gx_radps,gy_radps,gz_radps,ax_mps2,ay_mps2,az_mps2".split(",")
GNSS_HEADER = (
    "t_s,lat_deg,lon_deg,height_m,vn_mps,ve_mps,vd_mps,"
    "pos_std_n_m,pos_std_e_m,pos_std_d_m,vel_std_n_mps,vel_std_e_mps,vel_std_d_mps,heading_rad"
).split(",")


def imu_rows():
    # Real cadence with alternation introduced only by microsecond quantization.
    return [[t, 0.125, -0.25, 0.5, 1.0, -2.0, 9.8125] for t in (
        0.19115837633609772, 0.20120801734924318,
        0.21125765848159792, 0.22130729961395266,
    )]


def gnss_rows():
    # Include anisotropic uncertainties, down velocity and a misleading held course.
    return [[t, 43.4789936, -79.6924746, 128.783, -0.866, -0.736, -0.068,
             1.0, 2.0, 3.0, 0.25, 0.5, 0.75, 0.0] for t in (1.0, 1.5, 3.0)]


class PreparationTests(unittest.TestCase):
    def setUp(self):
        self.temporary = tempfile.TemporaryDirectory(prefix="nxrs-playback-test-")
        self.addCleanup(self.temporary.cleanup)
        self.directory = Path(self.temporary.name)
        self.source = self.directory / "source"
        self.output = self.directory / "prepared" / "recording.bin"

    def fixture(self, imu=None, gnss=None, gnss_header=None):
        self.source.mkdir(exist_ok=True)
        manifest = {"schema": "generic-replay-v1", "dataset_id": "measured-fixture", "files": {}}
        for kind, header, rows in (
            ("imu", IMU_HEADER, imu if imu is not None else imu_rows()),
            ("gnss", gnss_header or GNSS_HEADER, gnss if gnss is not None else gnss_rows()),
        ):
            path = self.source / f"{kind}.csv.gz"
            count = 0
            first = last = None
            with gzip.open(path, "wt", encoding="utf-8", newline="") as target:
                writer = csv.writer(target)
                writer.writerow(header)
                for row in rows:
                    writer.writerow(row)
                    count += 1
                    if first is None:
                        first = row[0]
                    last = row[0]
            manifest["files"][kind] = {
                "path": path.name, "encoding": "gzip", "columns": header,
                "bytes": path.stat().st_size,
                "sha256": hashlib.sha256(path.read_bytes()).hexdigest(),
                "rows": count, "first_t_s": first, "last_t_s": last,
            }
        # A decoder must not open reference estimates even when a manifest lists them.
        (self.source / "reference_motion.csv.gz").write_bytes(b"not gzip; not a measurement")
        manifest["files"]["reference_motion"] = {"path": "reference_motion.csv.gz"}
        (self.source / "manifest.json").write_text(json.dumps(manifest))
        return manifest

    def test_wire_layout_preserves_measured_units_axes_epochs_and_gaps(self):
        self.fixture()
        summary = PLAYBACK.prepare(self.source, self.output)
        data = self.output.read_bytes()
        self.assertEqual(len(data), 64 + 4 * 28 + 3 * 64)
        self.assertEqual(struct.unpack_from("<8sHH7IQQQ", data), (
            b"NXRSPL01", 1, 64, 0, 4, 3, 10050, 28, 64,
            2_808_842, 191_158, 64, 176,
        ))
        first = struct.unpack_from("<I6f", data, 64)
        self.assertEqual(first, (0, 0.125, -0.25, 0.5, 1.0, -2.0, 9.8125))
        times = [struct.unpack_from("<I", data, 64 + i * 28)[0] for i in range(4)]
        self.assertEqual(times, [0, 10_050, 20_100, 30_149])
        fix = struct.unpack_from("<I3d9f", data, 176)
        self.assertEqual(fix[:4], (808_842, 43.4789936, -79.6924746, 128.783))
        for actual, expected in zip(fix[4:7], (-0.866, -0.736, -0.068)):
            self.assertAlmostEqual(actual, expected, places=6)
        self.assertEqual(fix[7:], (1.0, 2.0, 3.0, 0.25, 0.5, 0.75))
        self.assertEqual(summary["gnss_gaps"], [{
            "previous_source_s": 1.5, "next_source_s": 3.0,
            "previous_relative_us": 1_308_842, "next_relative_us": 2_808_842,
            "gap_us": 1_500_000,
        }])
        self.assertEqual(summary["output"]["sha256"], hashlib.sha256(data).hexdigest())
        self.assertNotIn(b"not a measurement", data)
        self.assertEqual(tomllib.loads(self.output.with_suffix(".toml").read_text()),
                         {"playback": {"dataset": "recording.bin"}})

    def test_manifest_records_source_hashes_and_export_is_reproducible(self):
        manifest = self.fixture()
        summary = PLAYBACK.prepare(self.source, self.output)
        before = [self.output.with_suffix(suffix).read_bytes() for suffix in (".bin", ".json", ".toml")]
        PLAYBACK.prepare(self.source, self.output)
        after = [self.output.with_suffix(suffix).read_bytes() for suffix in (".bin", ".json", ".toml")]
        self.assertEqual(before, after)
        for kind in ("imu", "gnss"):
            self.assertEqual(summary["source"]["inputs"][kind]["sha256"],
                             manifest["files"][kind]["sha256"])
        self.assertEqual(json.loads(before[1]), summary)
        self.assertIn("reference_*", summary["excluded"])

    def test_bad_checksum_preserves_previous_output(self):
        manifest = self.fixture()
        manifest["files"]["imu"]["sha256"] = "0" * 64
        (self.source / "manifest.json").write_text(json.dumps(manifest))
        self.output.parent.mkdir()
        self.output.write_bytes(b"previous qualified recording")
        with self.assertRaisesRegex(ValueError, "SHA-256 mismatch"):
            PLAYBACK.prepare(self.source, self.output)
        self.assertEqual(self.output.read_bytes(), b"previous qualified recording")
        self.assertFalse(list(self.output.parent.glob(".sensor-playback-*")))

    def test_rejects_missing_3d_values_bad_accuracy_and_f32_overflow(self):
        for kind, column, value in (
            ("gnss", 6, float("nan")), ("gnss", 8, 0.0),
            ("gnss", 12, 1e-100), ("gnss", 1, 91.0),
            ("imu", 4, float("inf")), ("imu", 1, 1e100),
        ):
            with self.subTest(kind=kind, column=column, value=value):
                rows = imu_rows() if kind == "imu" else gnss_rows()
                rows[0][column] = value
                self.fixture(**{kind: rows})
                with self.assertRaises(ValueError):
                    PLAYBACK.prepare(self.source, self.output)
                self.assertFalse(self.output.exists())

    def test_window_preserves_source_epochs_and_recorded_gnss_gap(self):
        imu = [[t, 0.125, -0.25, 0.5, 1.0, -2.0, 9.8125]
               for t in (0.5, 1.0, 1.5, 2.0, 2.5, 3.0, 3.5)]
        self.fixture(imu=imu)
        summary = PLAYBACK.prepare(self.source, self.output, (1_000_000, 3_000_000))
        self.assertEqual(summary["source_window_us"], [1_000_000, 3_000_000])
        self.assertEqual(summary["time"]["source_start_us"], 1_000_000)
        self.assertEqual(summary["time"]["duration_us"], 2_000_000)
        self.assertEqual(summary["streams"]["imu"]["rows"], 5)
        self.assertEqual(summary["streams"]["gnss"]["rows"], 3)
        self.assertEqual(summary["gnss_gaps"][0]["gap_us"], 1_500_000)
        data = self.output.read_bytes()
        self.assertEqual([record[0] for record in struct.iter_unpack("<I6f", data[64:64 + 5 * 28])],
                         [0, 500_000, 1_000_000, 1_500_000, 2_000_000])

    def test_rejects_reordered_epochs_quantization_collisions_and_imu_gaps(self):
        for times in ((1.0, 0.99), (1.0, 1.0000001), (0.0, 0.01, 0.03)):
            with self.subTest(times=times):
                rows = [[t, 0.0, 0.0, 0.0, 0.0, 0.0, 9.8] for t in times]
                self.fixture(imu=rows)
                with self.assertRaisesRegex(ValueError, "epochs must increase|continuous nominal cadence"):
                    PLAYBACK.prepare(self.source, self.output)
                self.assertFalse(self.output.exists())

    def test_rejects_duration_overflow_without_truncation(self):
        rows = gnss_rows()
        rows[-1][0] = 4300.0
        self.fixture(gnss=rows)
        with self.assertRaisesRegex(ValueError, "duration limit"):
            PLAYBACK.prepare(self.source, self.output)
        self.assertFalse(self.output.exists())

    def test_rejects_imu_period_unsupported_by_runtime_header(self):
        rows = [[t, 0.0, 0.0, 0.0, 0.0, 0.0, 9.8] for t in (0.0, 1.000001)]
        self.fixture(imu=rows)
        with self.assertRaisesRegex(ValueError, "nominal IMU interval"):
            PLAYBACK.prepare(self.source, self.output)
        self.assertFalse(self.output.exists())

    def test_legacy_nan_course_is_ignored_and_covariance_extensions_are_not_discarded(self):
        rows = gnss_rows()
        rows[0][-1] = float("nan")
        self.fixture(gnss=rows)
        PLAYBACK.prepare(self.source, self.output)
        before = self.output.read_bytes()
        # Cross terms cannot be represented by version one's diagonal uncertainties.
        self.fixture(gnss=[row + [0.01, 0.0, 0.0] for row in rows],
                     gnss_header=GNSS_HEADER + ["vel_cov_ne_m2ps2", "vel_cov_nd_m2ps2", "vel_cov_ed_m2ps2"])
        with self.assertRaisesRegex(ValueError, "unsupported gnss columns"):
            PLAYBACK.prepare(self.source, self.output)
        self.assertEqual(self.output.read_bytes(), before)

    def test_cli_writes_a_single_relative_overlay_and_checks_source(self):
        self.fixture()
        result = subprocess.run([
            sys.executable, str(SCRIPT), "--source", str(self.source),
            "--output", str(self.output),
        ], capture_output=True, text=True, timeout=10)
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(json.loads(result.stdout)["streams"]["imu"]["rows"], 4)
        self.assertEqual(self.output.with_suffix(".toml").read_text(),
                         '[playback]\ndataset = "recording.bin"\n')

    def test_large_input_is_streamed_with_bounded_python_memory(self):
        peaks = []
        for count in (100, 20_000):
            self.fixture(imu=([i * 0.01, 0.1, -0.2, 0.3, 1.0, 2.0, 9.8] for i in range(count)))
            tracemalloc.start()
            try:
                PLAYBACK.prepare(self.source, self.output)
                peaks.append(tracemalloc.get_traced_memory()[1])
            finally:
                tracemalloc.stop()
        # Materializing all CSV rows or the binary would exceed this growth bound.
        self.assertLess(peaks[1] - peaks[0], 512 * 1024, peaks)


if __name__ == "__main__":
    unittest.main()
