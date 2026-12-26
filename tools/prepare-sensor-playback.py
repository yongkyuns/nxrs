#!/usr/bin/env python3
"""Prepare measured IMU/GNSS rows for bounded, real-time device playback.

Only the Python standard library is required. Input CSVs are read in two streaming
passes; reference estimates are never opened. See sensor-playback.md for the wire
format, timing contract and source qualification limits.
"""

from __future__ import annotations

import argparse
import csv
from dataclasses import dataclass
import gzip
import hashlib
import json
import math
import os
from pathlib import Path
import re
import struct
import subprocess
import tempfile


ROOT = Path(__file__).resolve().parents[1]
DATASET = "covered-parking-urban-drive-gnss-outage-001"
MAGIC = b"NXRSPL01"
HEADER = struct.Struct("<8sHH7IQQQ")
IMU = struct.Struct("<I6f")
GNSS = struct.Struct("<I3d9f")
U32_MAX = (1 << 32) - 1
U64_MAX = (1 << 64) - 1
IMU_COLUMNS = (
    "t_s", "gx_radps", "gy_radps", "gz_radps",
    "ax_mps2", "ay_mps2", "az_mps2",
)
GNSS_COLUMNS = (
    "t_s", "lat_deg", "lon_deg", "height_m", "vn_mps", "ve_mps", "vd_mps",
    "pos_std_n_m", "pos_std_e_m", "pos_std_d_m",
    "vel_std_n_mps", "vel_std_e_mps", "vel_std_d_mps",
)


def sha256(path: Path) -> str:
    result = hashlib.sha256()
    with path.open("rb") as source:
        while block := source.read(64 * 1024):
            result.update(block)
    return result.hexdigest()


def microseconds(seconds: float) -> int:
    if not math.isfinite(seconds) or seconds < 0:
        raise ValueError("capture time must be finite and nonnegative")
    result = math.floor(seconds * 1_000_000 + 0.5)
    if result > U64_MAX:
        raise ValueError("capture time exceeds the u64 microsecond range")
    return result


def samples(path: Path, kind: str, window: tuple[int, int] | None = None):
    """Yield source seconds, quantized epoch and validated measurement fields."""
    required = IMU_COLUMNS if kind == "imu" else GNSS_COLUMNS
    with gzip.open(path, "rt", encoding="utf-8", newline="") as source:
        reader = csv.reader(source)
        columns = tuple(next(reader, ()))
        extra = columns[len(required):]
        if columns[:len(required)] != required or (
            extra and (kind != "gnss" or extra not in (("heading_rad",), ("course_rad",)))
        ):
            raise ValueError(f"{path.name}: unsupported {kind} columns")
        for line, row in enumerate(reader, 2):
            if not row:
                continue
            if len(row) != len(columns):
                raise ValueError(f"{path.name}:{line}: wrong column count")
            try:
                values = tuple(float(value) for value in row[:len(required)])
                if not all(math.isfinite(value) for value in values):
                    raise ValueError("measurements must be finite")
                epoch = microseconds(values[0])
                if kind == "gnss":
                    if not -90 <= values[1] <= 90 or not -180 <= values[2] <= 180:
                        raise ValueError("latitude or longitude is out of range")
                    if any(value <= 0 for value in values[7:13]):
                        raise ValueError("all position and velocity deviations must be positive")
                floats = values[1:] if kind == "imu" else values[4:]
                packed = struct.pack(f"<{len(floats)}f", *floats)
                rounded = struct.unpack(f"<{len(floats)}f", packed)
                if not all(math.isfinite(value) for value in rounded):
                    raise ValueError("measurement exceeds the finite f32 range")
                if kind == "gnss" and any(value <= 0 for value in rounded[3:]):
                    raise ValueError("accuracy underflows the positive f32 range")
            except (ValueError, OverflowError, struct.error) as error:
                raise ValueError(f"{path.name}:{line}: {error}") from error
            # Legacy course is deliberately omitted, including held zero or NaN.
            if window is None or window[0] <= epoch <= window[1]:
                yield values[0], epoch, values[1:]


@dataclass
class Stream:
    rows: int
    first_s: float
    last_s: float
    first_us: int
    last_us: int
    min_interval_us: int | None
    max_interval_us: int | None


def inspect(path: Path, kind: str, window: tuple[int, int] | None = None) -> Stream:
    result = None
    for seconds, epoch, _ in samples(path, kind, window):
        if result is None:
            result = Stream(1, seconds, seconds, epoch, epoch, None, None)
            continue
        interval = epoch - result.last_us
        if interval <= 0:
            raise ValueError(f"{path.name}: epochs must increase after microsecond rounding")
        result.min_interval_us = min(result.min_interval_us or interval, interval)
        result.max_interval_us = max(result.max_interval_us or interval, interval)
        result.rows += 1
        result.last_s, result.last_us = seconds, epoch
        if result.rows > U32_MAX:
            raise ValueError(f"{path.name}: record count exceeds the format limit")
    if result is None or (kind == "imu" and result.rows < 2):
        raise ValueError(f"{path.name}: need at least two IMU rows and one GNSS row")
    return result


def repository_identity(directory: Path) -> dict:
    try:
        result = subprocess.run(
            ["git", "-C", str(directory), "rev-parse", "--show-toplevel", "HEAD"],
            capture_output=True, text=True, timeout=5, check=True,
        ).stdout.splitlines()
        root, revision = Path(result[0]), result[1]
        if not re.fullmatch(r"[0-9a-f]{40,64}", revision):
            raise ValueError("invalid Git revision")
        return {"checkout": str(root), "revision": revision,
                "dataset_path": directory.relative_to(root).as_posix()}
    except (OSError, ValueError, IndexError, subprocess.SubprocessError):
        return {"checkout": None, "revision": None, "dataset_path": str(directory)}


def write_text_atomic(path: Path, text: str) -> None:
    temporary = None
    try:
        with tempfile.NamedTemporaryFile(
            mode="w", encoding="utf-8", newline="\n", dir=path.parent,
            prefix=".sensor-playback-", delete=False,
        ) as target:
            temporary = Path(target.name)
            target.write(text)
        os.replace(temporary, path)
    finally:
        if temporary is not None:
            temporary.unlink(missing_ok=True)


def prepare(source: Path, output: Path | None = None,
            window: tuple[int, int] | None = None) -> dict:
    directory = source.expanduser().resolve()
    if not (directory / "manifest.json").is_file():
        directory = directory / "web" / "datasets" / DATASET
    manifest_path = directory / "manifest.json"
    with manifest_path.open(encoding="utf-8") as manifest_file:
        manifest = json.load(manifest_file)
    if manifest.get("schema") != "generic-replay-v1":
        raise ValueError("source manifest must use generic-replay-v1")
    dataset_id = manifest.get("dataset_id", "")
    if not isinstance(dataset_id, str) or not re.fullmatch(r"[A-Za-z0-9][A-Za-z0-9_-]*", dataset_id):
        raise ValueError("source manifest needs a safe dataset_id")

    paths, stats, inputs = {}, {}, {}
    for kind in ("imu", "gnss"):
        info = manifest.get("files", {}).get(kind, {})
        filename = f"{kind}.csv.gz"
        if info.get("path") != filename or info.get("encoding") != "gzip":
            raise ValueError(f"source manifest must name gzip {filename}")
        path = directory / filename
        digest = sha256(path)
        if path.stat().st_size != info.get("bytes") or digest != info.get("sha256"):
            raise ValueError(f"{filename}: source manifest byte count or SHA-256 mismatch")
        stream = inspect(path, kind)
        if stream.rows != info.get("rows") or (
            stream.first_s != info.get("first_t_s") or stream.last_s != info.get("last_t_s")
        ):
            raise ValueError(f"{filename}: source manifest row count or time span mismatch")
        paths[kind], stats[kind] = path, stream
        inputs[kind] = {"path": filename, "bytes": path.stat().st_size, "sha256": digest}

    if window is not None:
        if not 0 <= window[0] < window[1] or output is None:
            raise ValueError("a playback window needs increasing nonnegative times and an explicit output")
        # Validate the complete source against its manifest before selecting
        # the excerpt, and preserve its original capture epochs.
        stats = {kind: inspect(path, kind, window) for kind, path in paths.items()}
    imu, gnss = stats["imu"], stats["gnss"]
    origin = min(imu.first_us, gnss.first_us)
    duration = max(imu.last_us, gnss.last_us) - origin
    if duration > U32_MAX:
        raise ValueError("recording exceeds the u32 relative-microsecond duration limit")
    period = math.floor((imu.last_us - imu.first_us) / (imu.rows - 1) + 0.5)
    if not 1 <= period <= 1_000_000:
        raise ValueError("nominal IMU interval must be between 1 and 1,000,000 microseconds")
    if imu.min_interval_us < period - 1 or imu.max_interval_us > period + 1:
        raise ValueError("IMU rows must have continuous nominal cadence; gaps cannot be hidden")

    output = (output or ROOT / "target" / "playback" / f"{dataset_id}.bin").expanduser().resolve()
    if output.suffix != ".bin":
        raise ValueError("output must have a .bin suffix; .json and .toml are its sidecars")
    output.parent.mkdir(parents=True, exist_ok=True)
    imu_offset = HEADER.size
    gnss_offset = imu_offset + IMU.size * imu.rows
    header = HEADER.pack(
        MAGIC, 1, HEADER.size, 0, imu.rows, gnss.rows, period,
        IMU.size, GNSS.size, duration, origin, imu_offset, gnss_offset,
    )
    gaps = []
    temporary = None
    try:
        with tempfile.NamedTemporaryFile(
            mode="wb", dir=output.parent, prefix=".sensor-playback-", delete=False,
        ) as target:
            temporary = Path(target.name)
            target.write(header)
            for _, epoch, values in samples(paths["imu"], "imu", window):
                target.write(IMU.pack(epoch - origin, *values))
            previous = None
            for seconds, epoch, values in samples(paths["gnss"], "gnss", window):
                target.write(GNSS.pack(epoch - origin, *values))
                if previous is not None and epoch - previous[1] > gnss.min_interval_us + 1:
                    gaps.append({
                        "previous_source_s": previous[0], "next_source_s": seconds,
                        "previous_relative_us": previous[1] - origin,
                        "next_relative_us": epoch - origin, "gap_us": epoch - previous[1],
                    })
                previous = seconds, epoch
        expected_size = gnss_offset + GNSS.size * gnss.rows
        if temporary.stat().st_size != expected_size or any(
            sha256(paths[kind]) != inputs[kind]["sha256"] for kind in ("imu", "gnss")
        ):
            raise ValueError("source changed while preparing playback")
        output_digest = sha256(temporary)
        os.replace(temporary, output)
    finally:
        if temporary is not None:
            temporary.unlink(missing_ok=True)

    summary = {
        "schema": "nxrs-sensor-playback-v1", "dataset_id": dataset_id,
        "source": {**repository_identity(directory),
                   "manifest_path": str(manifest_path), "manifest_sha256": sha256(manifest_path),
                   "inputs": inputs},
        "output": {"path": output.name, "bytes": expected_size, "sha256": output_digest,
                   "header_bytes": HEADER.size, "imu_record_bytes": IMU.size,
                   "gnss_record_bytes": GNSS.size},
        "time": {"source_start_us": origin, "duration_us": duration,
                 "capture_resolution_us": 1, "imu_period_us": period},
        "streams": {
            kind: {"rows": stream.rows, "first_source_s": stream.first_s,
                   "last_source_s": stream.last_s, "first_relative_us": stream.first_us - origin,
                   "last_relative_us": stream.last_us - origin,
                   "min_interval_us": stream.min_interval_us, "max_interval_us": stream.max_interval_us}
            for kind, stream in stats.items()
        },
        "gnss_gaps": gaps,
        "excluded": ["reference_*", "course_rad", "heading_rad", "UTC"],
        "scalar_accuracy_mapping": {
            "hAcc": "max(pos_std_n_m, pos_std_e_m)", "vAcc": "pos_std_d_m",
            "sAcc": "max(vel_std_n_mps, vel_std_e_mps, vel_std_d_mps)",
        },
    }
    if window is not None:
        summary["source_window_us"] = list(window)
    write_text_atomic(output.with_suffix(".json"), json.dumps(summary, indent=2, sort_keys=True) + "\n")
    write_text_atomic(output.with_suffix(".toml"),
                      "[playback]\ndataset = " + json.dumps(output.name, ensure_ascii=False) + "\n")
    return summary


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--source", type=Path, required=True,
                        help="imu_gnss_fusion checkout or generic replay package directory")
    parser.add_argument("--output", type=Path,
                        help=".bin output; default: target/playback/<dataset_id>.bin")
    parser.add_argument("--window", nargs=2, type=float, metavar=("START_S", "END_S"),
                        help="inclusive source-time window in seconds; requires --output")
    args = parser.parse_args()
    try:
        window = tuple(microseconds(value) for value in args.window) if args.window else None
        summary = prepare(args.source, args.output, window)
    except (OSError, ValueError, EOFError, csv.Error, struct.error) as error:
        parser.exit(2, f"error: {error}\n")
    print(json.dumps(summary, indent=2, sort_keys=True))


if __name__ == "__main__":
    main()
