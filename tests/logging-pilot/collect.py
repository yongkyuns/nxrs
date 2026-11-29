#!/usr/bin/env python3
"""Freeze normal full-product build evidence before another frontend invocation."""
import argparse
import hashlib
import json
from pathlib import Path
import re
import shutil
import subprocess
import sys


def sha(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()


def command(*args):
    return subprocess.check_output(args, text=True)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--root", type=Path, default=Path(__file__).resolve().parents[2])
    parser.add_argument("--build", type=Path, required=True)
    parser.add_argument("--output", type=Path, required=True)
    parser.add_argument("--case", required=True)
    args = parser.parse_args()
    root, build, out = args.root.resolve(), args.build.resolve(), args.output.resolve()
    sys.path.insert(0, str(root / "tests"))
    from rtos_harness.images import esp_idf_section_accounting, parse_sections

    assert (build / "provenance.txt").is_file(), "normal frontend provenance missing"
    assert (build / ".nxrs-build-cache.json").is_file(), "completed native receipt missing"
    provenance = dict(line.split("=", 1) for line in (build / "provenance.txt").read_text().splitlines() if "=" in line)
    assert provenance.get("target") == "xtensa-esp32s3-nuttx", "this accounting is for ESP32-S3"
    elf = build / "nuttx/nuttx"
    assert elf.is_file(), "final firmware ELF missing"
    out.mkdir(parents=True, exist_ok=True)
    files = {}
    names = [
        "nuttx/nuttx", "nuttx/nuttx.bin", "nuttx/nuttx.merged.bin", "nuttx/nuttx.map",
        "resolved.config", "resolved-profile.json", "native-context.json", "native-config.json",
        "rust-link.json", "std-patch.json", "build.json", "provenance.txt", "binaries.sha256",
        "std-source.json", "provider-selection.json", "kconfig-requests.json", "link-reuse.json",
        "cargo-messages.jsonl", "image-size.txt", "image-layout.txt", "xtensa-esp32s3-nuttx.json",
        "nuttx-patches.json", "nuttx-apps-patches.json", "esp-hal-patches.json",
        ".nxrs-build-cache.json", "abi-report.json", "abi-check.json", "downloads.sha256",
        "rust-symbol-pruning.json", "rust-symbols.txt", "rust-partial.map", "log-dictionary.sha256",
    ]
    for relative in names:
        source = build / relative
        if source.is_file():
            dest = out / Path(relative).name.lstrip(".")
            shutil.copy2(source, dest)
            files[relative] = {"sha256": sha(dest), "bytes": dest.stat().st_size}
    results = {}
    for name, argv in {
        "sections.txt": ["xtensa-esp32s3-elf-readelf", "-W", "-S", str(elf)],
        "segments.txt": ["xtensa-esp32s3-elf-readelf", "-W", "-l", str(elf)],
        "symbols-sized.txt": ["xtensa-esp32s3-elf-nm", "-C", "-S", "--size-sort", "--radix=d", str(elf)],
        "size.txt": ["xtensa-esp32s3-elf-size", "-A", "-d", str(elf)],
    }.items():
        results[name] = command(*argv)
        (out / name).write_text(results[name])
    sections = parse_sections(results["sections.txt"])
    accounting = esp_idf_section_accounting(sections)
    accounting["note"] = (
        "Allocated ELF sections count stored bytes excluding NOBITS and ESP dummy padding. "
        "Static resident RAM includes IRAM/DRAM/BSS/noinit once, excludes address gaps and "
        "the rwdata alias. Image file length includes packaging alignment. Static linked "
        "footprint does not measure physical execution or runtime heap/stack usage."
    )
    source_hashes = {}
    listed = subprocess.check_output(
        ["git", "-C", str(root), "ls-files", "-z", "--cached", "--others", "--exclude-standard"]
    )
    for name in sorted(set(listed.decode().split("\0")) - {""}):
        path = root / name
        if path.is_file() and not path.is_symlink() and not path.resolve().is_relative_to(out):
            source_hashes[name] = sha(path)
    (out / "source-sha256.json").write_text(json.dumps(source_hashes, indent=2) + "\n")
    float_symbols = []
    pattern = re.compile(r"^\s*(\d+)\s+(\d+)\s+(\S)\s+(.+)$")
    for line in results["symbols-sized.txt"].splitlines():
        match = pattern.match(line)
        if not match:
            continue
        address, size, kind, name = match.groups()
        numeric_formatter = re.search(r"core::num::(?:imp::)?(?:flt2dec|bignum|diy_float)::", name)
        float_trait = re.search(r"<&?f(?:32|64) as core::fmt::(?:Display|Debug|LowerExp|UpperExp)>", name)
        if "core::fmt::float" in name or numeric_formatter or float_trait:
            float_symbols.append({"address": int(address), "bytes": int(size), "kind": kind, "symbol": name})
    result = {
        "case": args.case,
        "source_root": str(root),
        "source_head": command("git", "-C", str(root), "rev-parse", "HEAD").strip(),
        "source_status": command("git", "-C", str(root), "status", "--porcelain=v1"),
        "source_inventory_sha256": sha(out / "source-sha256.json"),
        "build_directory": str(build),
        "scope": f"Normal cargo nxrs linked ESP32-S3 firmware: {provenance['deployment']}; no physical execution or runtime heap/stack measurement",
        "provenance": provenance,
        "sections": sections,
        "accounting": accounting,
        "files": files,
        "selected_float_formatter_symbols": float_symbols,
        "float_formatter_note": "Named retained Rust formatter symbols; shared by nonlogging wire/display code, not attributable log-only cost. Symbol sizes can exclude literal pools and should not replace ELF section totals.",
    }
    (out / "footprint.json").write_text(json.dumps(result, indent=2) + "\n")
    print(json.dumps({"case": args.case, "accounting": accounting, "image_bytes": files.get("nuttx/nuttx.bin", {}).get("bytes"), "elf_sha256": sha(elf)}, indent=2))


if __name__ == "__main__":
    main()
