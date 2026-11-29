#!/usr/bin/env python3
"""Check actual production log text and record allocation calls on the host."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import subprocess

parser = argparse.ArgumentParser()
parser.add_argument("--out", type=Path, required=True)
args = parser.parse_args()
here = Path(__file__).resolve().parent
args.out.mkdir(parents=True, exist_ok=True)
target = Path(os.environ.get("CARGO_TARGET_DIR", args.out / "target"))
env = dict(os.environ, CARGO_TARGET_DIR=str(target.resolve()))
subprocess.run(["cargo", "build", "--locked", "--release", "--manifest-path", str(here / "Cargo.toml")], env=env, check=True)
binary = target / "release/nxrs-logging-text-experiment"
messages = [
    "link online",
    "seq=42 sat=12 rssi=-73 uptime=10000000001",
    "lat=43.6426 hdop=0.85",
    "state=Online { attempts: 3, registered: true }",
    "tag=net-ready",
]
result = {"scope": "host production formatter; not firmware footprint or timing", "cases": {}}
for case, count in [("scalar", 2), ("rich", 5)]:
    run = subprocess.run([str(binary), case], check=True, capture_output=True)
    (args.out / f"{case}.txt").write_bytes(run.stdout)
    (args.out / f"{case}.stats.json").write_bytes(run.stderr)
    expected = "".join(f"[INFO logging-study] {text}\n" for text in messages[:count]).encode()
    assert run.stdout == expected, (case, run.stdout)
    stats = json.loads(run.stderr)
    assert stats["records"] == count
    assert stats["bytes"] == len(run.stdout)
    assert stats["record_allocations"] == 0
    stats["payload_bytes_without_prefix"] = sum(len(x.encode()) + 1 for x in messages[:count])
    stats["sha256"] = hashlib.sha256(run.stdout).hexdigest()
    result["cases"][case] = stats
(args.out / "summary.json").write_text(json.dumps(result, indent=2) + "\n")
print(json.dumps(result, indent=2))
