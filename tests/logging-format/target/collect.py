#!/usr/bin/env python3
"""Freeze linked-footprint evidence before the next normal frontend build."""
import argparse
import hashlib
import json
from pathlib import Path
import shutil
import subprocess
import sys

ROOT = Path(__file__).resolve().parents[3]
sys.path.insert(0, str(ROOT / "tests"))
from rtos_harness.images import esp_idf_section_accounting, parse_sections

EXPERIMENT_SOURCE_STATE = (
    "Repository base HEAD plus added experiment fixtures. Fixtures were untracked "
    "at build time; source_sha256 binds their bytes. The frontend's nxrs_dirty=no "
    "uses tracked files only and does not mean this is an unmodified stock-main image."
)


def sha(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--build", type=Path, required=True)
    parser.add_argument("--case", required=True)
    parser.add_argument("--output", type=Path, required=True)
    parser.add_argument("--prefix", default="xtensa-esp32s3-elf-")
    args = parser.parse_args()
    args.output.mkdir(parents=True, exist_ok=True)
    source = args.build / "nuttx/nuttx"
    assert source.is_file(), "normal NuttX link did not produce an ELF"
    assert (args.build / "provenance.txt").is_file(), "normal frontend did not finish provenance"
    assert (args.build / ".nxrs-build-cache.json").is_file(), "normal frontend did not finish its receipt"
    files = {}
    for relative in (
        "nuttx/nuttx", "nuttx/nuttx.bin", "nuttx/nuttx.merged.bin", "nuttx/nuttx.map",
        "resolved.config", "resolved-profile.json", "native-context.json",
        "native-config.json", "rust-link.json", "std-patch.json", "build.json",
        "provenance.txt", "binaries.sha256", "std-source.json", "provider-selection.json",
        "kconfig-requests.json", "link-reuse.json", "cargo-messages.jsonl",
        "image-size.txt", "image-layout.txt", "xtensa-esp32s3-nuttx.json",
        "nuttx-patches.json", "nuttx-apps-patches.json", "esp-hal-patches.json",
        ".nxrs-build-cache.json", "abi-report.json", "abi-check.json",
    ):
        path = args.build / relative
        if path.is_file():
            destination = args.output / Path(relative).name.lstrip(".")
            shutil.copy2(path, destination)
            files[relative] = {"sha256": sha(destination), "bytes": destination.stat().st_size}
    commands = {
        "sections.txt": [args.prefix + "readelf", "-W", "-S", str(source)],
        "symbols.txt": [args.prefix + "nm", "-C", "-S", "--size-sort", "--radix=d", str(source)],
        "size.txt": [args.prefix + "size", "-A", "-d", str(source)],
    }
    results = {}
    for name, command in commands.items():
        results[name] = subprocess.check_output(command, text=True)
        (args.output / name).write_text(results[name])
    sections = parse_sections(results["sections.txt"])
    sources = {}
    for subtree in ("target", "defmt-host", "nuttx-notes"):
        for path in sorted((ROOT / "tests/logging-format" / subtree).rglob("*")):
            if path.is_file() and path.suffix in (".rs", ".c", ".h", ".toml", ".lock", ".conf", ".x", ".sh", ".py"):
                sources[str(path.relative_to(ROOT))] = sha(path)
    result = {
        "case": args.case,
        "experiment_source_state": EXPERIMENT_SOURCE_STATE,
        "repository_commit": subprocess.check_output(["git", "-C", str(ROOT), "rev-parse", "HEAD"], text=True).strip(),
        "build_directory": str(args.build.resolve()),
        "sections": sections,
        "accounting": esp_idf_section_accounting(sections),
        "files": files,
        "source_sha256": sources,
        "scope": "ESP32-S3 QEMU fixture, full std, release z/fat LTO, frontend default trace_only_backtrace=1 and panic_immediate_abort=1, identical 8192-byte SYSLOG RAMLOG; no physical CoreS3 measurement",
    }
    (args.output / "footprint.json").write_text(json.dumps(result, indent=2) + "\n")
    print(json.dumps({"case": args.case, **result["accounting"]}, indent=2))


if __name__ == "__main__":
    main()
