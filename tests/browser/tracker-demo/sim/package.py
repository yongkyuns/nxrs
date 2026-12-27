"""Package the verified SIM application and bind it to the recorded map assets."""
import gzip
import hashlib
import io
import json
from pathlib import Path
import sys
import tarfile


def recording_digest(firmware, expected):
    receipt = json.loads((firmware.parent / "resolved-profile.json").read_text())
    if (receipt["target"] != "wasm32-nuttx-sim"
            or receipt["profile"] != "nuttx-wasm-tracker-qualification"
            or len(receipt["cli_overlays"]) != 1):
        raise ValueError("unexpected SIM application build receipt")
    overlay = Path(receipt["cli_overlays"][0])
    recording = (overlay.parent / receipt["data"]["playback"]["dataset"]).resolve()
    dependency = next((entry for entry in receipt["dependencies"]
                       if Path(entry["path"]) == recording), None)
    if dependency is None or dependency["sha256"] != expected:
        raise ValueError("SIM build receipt does not match the recorded drive")
    with recording.open("rb") as data:
        if hashlib.file_digest(data, "sha256").hexdigest() != dependency["sha256"]:
            raise ValueError("SIM recording changed after firmware preparation")
    return dependency["sha256"]


def package(firmware, output):
    root = Path(__file__).resolve().parents[4]
    with tarfile.open(root / "website/examples/motion-tracker/recorded-drive.tar.gz") as archive:
        drive = json.load(archive.extractfile("manifest.json"))
    digest = recording_digest(firmware, drive["recording"]["sha256"])
    files = {name: (firmware / name).read_bytes() for name in ("nuttx.mjs", "nuttx.wasm")}
    files["Inter-LICENSE.txt"] = (root / "service/ui/fonts/OFL.txt").read_bytes()
    manifest = {
        "schema": 1,
        "recording_sha256": digest,
        "files": {name: {"bytes": len(data), "sha256": hashlib.sha256(data).hexdigest()}
                  for name, data in files.items()},
    }
    files["manifest.json"] = (json.dumps(manifest, indent=2, sort_keys=True) + "\n").encode()
    output.parent.mkdir(parents=True, exist_ok=True)
    with output.open("wb") as stream, gzip.GzipFile(filename="", mode="wb", fileobj=stream, mtime=0) as compressed:
        with tarfile.open(fileobj=compressed, mode="w") as archive:
            for name, data in sorted(files.items()):
                entry = tarfile.TarInfo(name)
                entry.size = len(data)
                entry.mode = 0o644
                archive.addfile(entry, io.BytesIO(data))


if __name__ == "__main__":
    package(*map(Path, sys.argv[1:]))
