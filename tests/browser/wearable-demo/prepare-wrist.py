#!/usr/bin/env python3
"""Prepare three aligned GalaxyPPG P02 wrist recording excerpts."""
import argparse
import bisect
import csv
import hashlib
import math
from pathlib import Path
import struct

SOURCE_HASHES = {
    "Event.csv": "5042eb3da9e98aa2fe5e2d2e7fa386ad4dee4c2ea15b7fa6dce85b13bed5445d",
    "E4/ACC.csv": "d1dc418d8ab7d52d54eba9a57fb31d21eafeb26c373416f434849b24e70b46c8",
    "E4/BVP.csv": "81a859dfba25beda949d7f6e7c96b7a94367a27106fcebc4244052ce4f5ea7ef",
    "E4/TEMP.csv": "9cab5254881f9326222287e1611ca61bdf7dee7844af8b6b67dcdeabef586635",
}
EXCERPTS = (("baseline", 20), ("walking", 20), ("rest-5", 40))
SAMPLE_COUNT = 60 * 25
PERIOD_US = 40_000


def read_signal(path, columns):
    with path.open(newline="") as file:
        rows = list(csv.DictReader(file))
    times = [int(row["timestamp"]) for row in rows]
    samples = [tuple(float(row[key]) for key in columns) for row in rows]
    if any(b <= a for a, b in zip(times, times[1:])):
        raise ValueError(f"unordered timestamps in {path}")
    return times, samples


def interpolate(signal, timestamp, period):
    times, samples = signal
    right = bisect.bisect_left(times, timestamp)
    if right == len(times):
        raise ValueError("recording ended before the requested sample")
    if times[right] == timestamp:
        return samples[right]
    if right == 0 or times[right] - times[right - 1] > 2 * period:
        raise ValueError("recording has a gap at the requested sample")
    fraction = (timestamp - times[right - 1]) / (times[right] - times[right - 1])
    return tuple(a + (b - a) * fraction for a, b in zip(samples[right - 1], samples[right]))


def prepare(source):
    for name, expected in SOURCE_HASHES.items():
        if hashlib.sha256((source / name).read_bytes()).hexdigest() != expected:
            raise ValueError(f"unexpected recorded source: {name}")
    with (source / "Event.csv").open(newline="") as file:
        events = {(row["session"], row["status"]): int(row["timestamp"]) * 1000
                  for row in csv.DictReader(file)}
    acceleration = read_signal(source / "E4/ACC.csv", ("x", "y", "z"))
    optical = read_signal(source / "E4/BVP.csv", ("value",))
    temperature = read_signal(source / "E4/TEMP.csv", ("value",))
    output = bytearray()
    for event, offset in EXCERPTS:
        start = events[event, "ENTER"] + offset * 1_000_000
        if start + SAMPLE_COUNT * PERIOD_US > events[event, "EXIT"]:
            raise ValueError(f"excerpt extends beyond {event}")
        for index in range(SAMPLE_COUNT):
            timestamp = start + index * PERIOD_US
            acc = [value * 9.80665 / 64 for value in interpolate(acceleration, timestamp, 31_250)]
            values = (*acc, *interpolate(optical, timestamp, 15_625),
                      *interpolate(temperature, timestamp, 250_000))
            if not all(map(math.isfinite, values)):
                raise ValueError("nonfinite recorded sample")
            output.extend(struct.pack("<5f", *values))
    return output


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("participant", type=Path, help="extracted Dataset/P02 directory")
    parser.add_argument("--out", type=Path, default=Path(__file__).with_name("wrist-recording.bin"))
    args = parser.parse_args()
    args.out.write_bytes(prepare(args.participant))
