#!/usr/bin/env python3
"""Reconstruct timed tracker reads from a private, finalized phone archive.

Optional CoreS3 fusion logs supply the selected positions on the same clock.
The simulator reads the normal v3 binary and dashboard wire formats.
"""
import argparse
import collections
import json
import pathlib
import re
import struct

SOURCES = ("imu_primary", "imu_secondary", "gnss")
FUSED = re.compile(r"selected IMU (\d+), t_us=(\d+), lat=([-\d.]+), lon=([-\d.]+)")


def capture(path, fusion_log=None):
    rows = [json.loads(line) for line in path.open()]
    if rows[0] != {"type": "header", "format": "nxrs-motion-tracker", "version": 1}:
        raise ValueError("expected a v1 tracker archive")
    if rows[-1].get("type") != "end" or not rows[-1].get("complete"):
        raise ValueError("qualification requires a complete capture")
    lanes = {source: [] for source in SOURCES}
    points = []
    for row in rows:
        if row["type"] in ("imu", "gnss"):
            lane = lanes[row["source"]]
            if lane and ((row["sequence"] - lane[-1]["sequence"]) & 0xffffffff) != 1:
                raise ValueError("source archive contains a sequence gap")
            lane.append(row)
        elif row["type"] == "position":
            points.append(row["position"])
    if any(not lane for lane in lanes.values()):
        raise ValueError("capture must contain both IMUs and GNSS")
    start = min(lane[0]["received_ms"] for lane in lanes.values())
    end = max(lane[-1]["received_ms"] for lane in lanes.values())
    if fusion_log:
        if points:
            raise ValueError("archive already contains fused positions")
        points = [{"imu": int(imu), "timestamp_us": int(time),
                   "lat_deg": float(lat), "lon_deg": float(lon)}
                  for imu, time, lat, lon in FUSED.findall(fusion_log.read_text(errors="replace"))
                  if start * 1000 <= int(time) <= end * 1000 + 999]
        if not points:
            raise ValueError("no selected positions overlap the archive clock")
    return lanes, sorted(points, key=lambda p: p["timestamp_us"]), start, end


def sensor_payload(row):
    source = SOURCES.index(row["source"]) + 1
    header = struct.pack("<BIQ", source, row["sequence"], row["received_ms"])
    if source == 3:
        return header + struct.pack("<ddf", row["lat_deg"], row["lon_deg"], row["speed_mps"])
    return header + struct.pack("<6f", *row["accel_mps2"], *row["gyro_rps"])


def binary_frames(rows):
    """Full-width float v3 batches. Keep UTC offsets and nil UTC intact."""
    batch = []
    offset = None
    for row in rows:
        utc = row.get("utc_ms")
        clock = utc - row["received_ms"] if utc is not None else -(1 << 63)
        if batch and (clock != offset or len(batch) == 16):
            body = struct.pack("<q", offset) + b"".join(batch)
            yield struct.pack("<BBH", 0xa5, 3, len(body)) + body
            batch = []
        offset = clock
        batch.append(sensor_payload(row))
    if batch:
        body = struct.pack("<q", offset) + b"".join(batch)
        yield struct.pack("<BBH", 0xa5, 3, len(body)) + body


def summary(latest, position, time):
    def reading(row, lifetime, keys):
        if row is None:
            return {"state": "waiting"}
        if time - row["received_ms"] > lifetime:
            return {"state": "stale"}
        value = {"state": "live", "seq": row["sequence"]}
        value.update({key: row[key] for key in keys if key in row})
        return value
    frame = {"v": 1, "imu": [reading(latest.get(source), 1000,
                                     ("received_ms", "accel_mps2", "gyro_rps"))
                            for source in SOURCES[:2]],
             "gnss": reading(latest.get("gnss"), 3000,
                             ("received_ms", "lat_deg", "lon_deg", "speed_mps"))}
    if position and time - position["timestamp_us"] // 1000 <= 3000:
        frame["position"] = position
    payload = json.dumps(frame, separators=(",", ":")).encode() + b"\n"
    if len(payload) > 768:
        raise ValueError("dashboard exceeds wire limit")
    return payload


def prepare(lanes, points, start, end, output):
    groups = collections.defaultdict(list)
    position_groups = {}
    for lane in lanes.values():
        for row in lane:
            groups[(row["received_ms"] - start + 49) // 50].append(row)
    for point in points:
        turn = (point["timestamp_us"] // 1000 - start + 49) // 50
        if turn in position_groups:
            raise ValueError("too many fused positions in one replay turn")
        position_groups[turn] = point
    latest = {}
    position = None
    chunks = 0
    with output.open("wb") as target:
        for turn in range((end - start + 49) // 50 + 1):
            time = start + turn * 50
            rows = sorted(groups[turn], key=lambda row: row["received_ms"])
            payload = b"".join(binary_frames(rows))
            for row in rows:
                latest[row["source"]] = row
            if turn in position_groups:
                position = position_groups[turn]
            if turn % 20 == 0 or turn in position_groups:
                payload += summary(latest, position, time)
            while payload:
                length = min(len(payload), (73, 251, 1024)[chunks % 3])
                target.write(struct.pack("<IH", turn * 50, length))
                target.write(payload[:length])
                payload = payload[length:]
                chunks += 1
    print(f"Prepared {chunks:,} timed reads over {(end - start)/1000:.3f} source seconds")


def verify(expected, actual):
    expected_lanes, expected_positions, start, end = expected
    actual_lanes, actual_positions, actual_start, actual_end = capture(actual)
    if (start, end) != (actual_start, actual_end):
        raise ValueError("capture time range changed")
    for source in SOURCES:
        before, after = expected_lanes[source], actual_lanes[source]
        if len(before) != len(after):
            raise ValueError(f"{source}: sample count changed")
        for a, b in zip(before, after):
            if sensor_payload(a) != sensor_payload(b) or a.get("utc_ms") != b.get("utc_ms"):
                raise ValueError(f"{source}: changed sample {a['sequence']}")
    if expected_positions != actual_positions:
        raise ValueError("fused position rows changed")
    print("Complete capture; all source sequences, times, sensor bits and fused positions match")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("archive", type=pathlib.Path)
    parser.add_argument("--fusion-log", type=pathlib.Path)
    parser.add_argument("--output", type=pathlib.Path)
    parser.add_argument("--verify-archive", type=pathlib.Path)
    args = parser.parse_args()
    expected = capture(args.archive, args.fusion_log)
    lanes, points, start, end = expected
    print("Source counts:", {key: len(value) for key, value in lanes.items()}, "fused:", len(points))
    if args.output:
        prepare(*expected, args.output)
    if args.verify_archive:
        verify(expected, args.verify_archive)


if __name__ == "__main__":
    main()
