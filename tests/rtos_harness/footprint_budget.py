"""Check the linked flash, packaged image, and static RAM of ESP32-S3 firmware."""

import argparse
import hashlib
import json
from pathlib import Path
import subprocess

from .images import esp_idf_section_accounting, parse_sections


def file_identity(path):
    digest = hashlib.sha256()
    with path.open("rb") as source:
        for chunk in iter(lambda: source.read(1024 * 1024), b""):
            digest.update(chunk)
    return {"bytes": path.stat().st_size, "sha256": digest.hexdigest()}


def build_artifacts(build):
    """Identify the retained build, including its merged firmware when available."""
    artifacts = {}
    missing = []
    for name in (
        "nuttx/nuttx", "nuttx/nuttx.bin", "nuttx/nuttx.merged.bin", "nuttx/.config", "resolved.config",
        "resolved-profile.json", "provider-selection.json", "provenance.txt",
        "abi-report.json", "binaries.sha256",
    ):
        artifact = build / name
        if not artifact.is_file():
            missing.append(name)
            continue
        artifacts[name] = file_identity(artifact)
    return artifacts, missing


def write_report(path, build, measurements, sections):
    """Bind static size checks to retained build artifacts, not the current checkout."""
    artifacts, missing = build_artifacts(build)
    report = {
        "schema": "nxrs-firmware-footprint-v1",
        "architecture": "xtensa",
        "passed": all(used <= limit for _, used, limit in measurements),
        "measurements": {
            name: {"bytes": used, "limit_bytes": limit, "remaining_bytes": limit - used,
                   "passed": used <= limit}
            for name, used, limit in measurements
        },
        "section_accounting": {key: value for key, value in sections.items() if key != "note"},
        "artifacts": artifacts,
        "missing_inputs": missing,
        "not_measured": ["runtime heap", "dynamic task stacks", "stack high-water marks",
                         "runtime latency", "per-library attribution"],
    }
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(json.dumps(report, indent=2, sort_keys=True) + "\n")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("build", type=Path)
    parser.add_argument("--linked-flash", type=int, required=True, help="maximum bytes")
    parser.add_argument("--image", type=int, required=True, help="maximum unpadded image bytes")
    parser.add_argument("--static-ram", type=int, required=True, help="maximum bytes")
    parser.add_argument("--readelf", default="xtensa-esp32s3-elf-readelf")
    parser.add_argument("--report", type=Path, help="retain a JSON size report with artifact hashes")
    args = parser.parse_args()

    nuttx = args.build / "nuttx"
    output = subprocess.check_output([args.readelf, "-W", "-h", "-S", nuttx / "nuttx"], text=True)
    if "Tensilica Xtensa" not in output or "EXEC (Executable file)" not in output:
        parser.error("expected a final Xtensa firmware ELF")
    totals = esp_idf_section_accounting(parse_sections(output))
    measurements = [
        ("Linked flash", totals["loadbearing_flash_bytes"], args.linked_flash),
        ("Packaged image", (nuttx / "nuttx.bin").stat().st_size, args.image),
        ("Static RAM", totals["resident_ram_bytes"], args.static_ram),
    ]
    for name, used, limit in measurements:
        if used <= 0 or limit <= 0:
            parser.error(f"{name} measurement and budget must be positive")
        status = "PASS" if used <= limit else "FAIL"
        print(f"{status} {args.build.name} {name}: {used:,} / {limit:,} B ({limit - used:+,} B remaining)")
    if args.report:
        write_report(args.report, args.build, measurements, totals)
    return int(any(used > limit for _, used, limit in measurements))


if __name__ == "__main__":
    raise SystemExit(main())
