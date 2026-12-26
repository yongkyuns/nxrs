#!/usr/bin/env bash
set -euo pipefail
fixture=$(cd "$(dirname "$0")" && pwd)
root=$(git -C "$fixture" rev-parse --show-toplevel)
if [[ $# != 2 ]]; then
    echo "usage: $0 OUTPUT_DIRECTORY RECORDING_OVERLAY" >&2
    exit 2
fi
out=$(mkdir -p "$1" && cd "$1" && pwd)
overlay=$(cd "$(dirname "$2")" && pwd)/$(basename "$2")
# The geographic tiles and embedded sensor data describe the same drive.
python3 - "$root" "$overlay" <<'PYTHON'
import hashlib, json, sys, tarfile, tomllib
from pathlib import Path
root, overlay = map(Path, sys.argv[1:])
with tarfile.open(root / "website/examples/motion-tracker/recorded-drive.tar.gz") as archive:
    manifest = json.load(archive.extractfile("manifest.json"))
recording = overlay.parent / tomllib.loads(overlay.read_text())["playback"]["dataset"]
with recording.open("rb") as data:
    digest = hashlib.file_digest(data, "sha256").hexdigest()
if digest != manifest["recording"]["sha256"]:
    raise SystemExit("The playback overlay must use the recording matching the browser map assets")
PYTHON
"$root/tests/browser/nuttx-sim/build.sh" "$fixture" "$out" nuttx-wasm-tracker-qualification "$overlay"
python3 "$fixture/package.py" "$out/nuttx" "$out/sim-drive.tar.gz"
# Stage the exact same runtime used by the website with the candidate firmware.
python3 - "$root" "$out" <<'PYTHON'
import sys
from pathlib import Path
root, out = map(Path, sys.argv[1:])
sys.path.insert(0, str(root / "website"))
import tracker_demo
tracker_demo.install(root, out / "site", sim_archive=out / "sim-drive.tar.gz")
PYTHON
