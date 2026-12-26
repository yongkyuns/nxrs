#!/usr/bin/env python3
"""Package four verified playback firmware images for the documentation site."""
import argparse
import hashlib
import io
import json
from pathlib import Path
import tarfile

from checks import BUSES, SENSORS, verify_selection

ROOT = Path(__file__).resolve().parents[3]


def package(builds, recording, glue, wasm, dataset_repo, archive):
    metadata = json.loads((recording / "recording.json").read_text())
    manifest = {"recording": metadata, "variants": {}}
    files = {"esp_emu.js": glue.read_bytes(), "esp_emu_bg.wasm": wasm.read_bytes()}
    revisions = set()
    for sensor, (_, driver, rate, wake) in SENSORS.items():
        model = metadata["models"][sensor]
        recording_name = f"{sensor}_recording.c"
        recording_hash = hashlib.sha256((recording / recording_name).read_bytes()).hexdigest()
        if (recording_hash != model["c_sha256"] or model["rate_millihz"] != rate
                or model["samples"] * 1000 != rate * metadata["duration_s"]):
            raise ValueError(f"inconsistent recording metadata for {sensor}")
        for bus, endpoint in BUSES.items():
            key = f"{sensor}-{bus}"
            build = builds / key
            verify_selection(build, sensor, bus)
            image = (build / "nuttx/nuttx.merged.bin").read_bytes()
            digest = hashlib.sha256(image).hexdigest()
            result, = json.loads((build / "results.json").read_text())
            if not result["success"] or result["image_sha256"] != digest:
                raise ValueError(f"missing native verification of {key}")
            provenance = (build / "provenance.txt").read_text().splitlines()
            revision, = (line.split("=", 1)[1] for line in provenance if line.startswith("nxrs="))
            embedded_hashes = [provenance[index + 1].split()[0] for index, line in enumerate(provenance[:-1])
                               if line.startswith("target_c_source=")
                               and Path(line.split("=", 1)[1]).name == recording_name]
            if embedded_hashes != [recording_hash]:
                raise ValueError(f"{key}: firmware was built with a different recording")
            revisions.add(revision)
            name = f"{key}.bin"
            files[name] = image
            manifest["variants"][key] = {"sensor": sensor, "bus": bus, "image": name,
                "sha256": digest, "driver": driver + ("Spi" if bus == "spi" else ""),
                "endpoint": endpoint, "wake": wake, "rate_millihz": rate,
                "samples": model["samples"]}
    if len(revisions) != 1:
        raise ValueError("all firmware builds must use the same NXRS source revision")
    manifest["firmware_revision"] = revisions.pop()
    manifest["emulator_sha256"] = hashlib.sha256(files["esp_emu_bg.wasm"]).hexdigest()
    files["manifest.json"] = (json.dumps(manifest, indent=2) + "\n").encode()
    with tarfile.open(ROOT / "website/examples/motion-tracker/assets.tar.gz", "r:gz") as tracker:
        for member in ("ESP-EMU.txt", "NXRS.txt", "NuttX-LICENSE.txt", "NuttX-NOTICE.txt",
                       "NuttX-Apps-LICENSE.txt", "NuttX-Apps-NOTICE.txt"):
            name = f"licenses/{member}"
            files[name] = tracker.extractfile(name).read()
    files["licenses/imu_gnss_fusion.txt"] = (dataset_repo / "LICENSE").read_bytes()
    archive.parent.mkdir(parents=True, exist_ok=True)
    with tarfile.open(archive, "w:gz") as bundle:
        for name, data in sorted(files.items()):
            member = tarfile.TarInfo(name)
            member.size = len(data)
            bundle.addfile(member, io.BytesIO(data))


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    for flag in ("builds", "recording", "glue", "wasm", "dataset-repo", "archive"):
        parser.add_argument(f"--{flag}", type=Path, required=True)
    args = parser.parse_args()
    package(args.builds, args.recording, args.glue, args.wasm, args.dataset_repo, args.archive)
