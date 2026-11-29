#!/usr/bin/env python3
"""Retain a normal CoreS3 clock witness or matched product backend build."""
import argparse
from datetime import datetime, timezone
import hashlib
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[3]
sys.path.insert(0, str(ROOT / "tests"))
from rtos_harness.images import esp_idf_section_accounting, parse_sections

ENVIRONMENT = (
    "CARGO_HOME", "RUSTUP_HOME", "RUSTUP_TOOLCHAIN", "PATH", "LD_LIBRARY_PATH",
    "BISON_PKGDATADIR", "M4", "CARGO_BUILD_JOBS", "NXRS_NUTTX_BUILD_JOBS",
    "RUSTC", "RUSTDOC", "RUSTFLAGS", "CARGO_PROFILE_RELEASE_LTO", "MAKEFLAGS",
    "NXRS_SHARED_NUTTX_STD_SYSROOT", "NXRS_SHARED_CARGO_TARGET_DIR",
    "NXRS_QEMU_TOOLS_DIR", "NXRS_ESP_HAL_3RDPARTY_CACHE", "NXRS_TARGET_C_FLAGS")


def digest(path):
    with Path(path).open("rb") as stream:
        return hashlib.file_digest(stream, "sha256").hexdigest()


def save(path, value):
    path.write_text(json.dumps(value, indent=2, sort_keys=True) + "\n")


def output(command):
    return subprocess.check_output(command, cwd=ROOT, text=True).strip()


def sources(tree):
    manifest = {}
    entries = subprocess.check_output(["git", "ls-tree", "-rz", tree], cwd=ROOT)
    for row in entries.split(b"\0"):
        if not row:
            continue
        info, raw_path = row.split(b"\t", 1)
        mode, kind, identity = info.decode().split()
        name = raw_path.decode()
        path = ROOT / name
        if kind == "commit":
            assert output(["git", "-C", str(path), "rev-parse", "HEAD"]) == identity
            manifest[name] = {"mode": mode, "git_commit": identity}
            continue
        content = os.readlink(path).encode() if mode == "120000" else path.read_bytes()
        blob = hashlib.sha1(b"blob " + str(len(content)).encode() + b"\0" + content).hexdigest()
        assert blob == identity, f"working source differs: {name}"
        manifest[name] = {"mode": mode, "git_blob": blob, "sha256": hashlib.sha256(content).hexdigest()}
    return manifest


def main(args):
    destination = args.output.resolve()
    destination.mkdir(parents=True, exist_ok=False)
    build = args.build.resolve()
    tree = output(["git", "rev-parse", "HEAD^{tree}"])
    before = sources(tree)
    save(destination / "sources-before.json", before)
    command = ["cargo", "nxrs", "build"]
    environment = os.environ.copy()
    if args.kind == "fixture":
        if args.variant != "enabled":
            raise ValueError("the public API witness requires the enabled backend")
        command += ["--manifest-path", "tests/nuttx-std/time-sync/Cargo.toml",
                    "--profile", "esp32s3-time-sync", "--features", "controller", "--size-optimized",
                    "--target-c-source", "tests/nuttx-std/time-sync/cores3/reference.c"]
        hal = build / "nuttx/arch/xtensa/src/chip/esp-hal-3rdparty"
        include = ["nuttx/esp32s3/include", "components/esp_common/include",
                   "components/soc/esp32s3/include", "components/soc/esp32s3/register",
                   "components/esp_hw_support/include"]
        if environment.get("NXRS_TARGET_C_FLAGS"):
            raise ValueError("fixture sets its exact target C include paths")
        environment["NXRS_TARGET_C_FLAGS"] = " ".join("-I" + str(hal / name) for name in include)
    else:
        command += ["--app", "motion-tracker", "--profile", "m5stack-cores3-stamp-catm"]
        for option in ("CLOCK_TIMEKEEPING", "CLOCK_ADJTIME"):
            command += ["--kconfig-enable" if args.variant == "enabled" else "--kconfig-disable", option]
    command += ["--out", str(build)]
    frontend = ROOT / "target/debug/nxrs-build"
    record = {"schema": 1, "kind": args.kind, "variant": args.variant,
              "command": command, "cwd": str(ROOT),
              "environment": {key: environment.get(key) for key in ENVIRONMENT},
              "source_commit": output(["git", "rev-parse", "HEAD"]), "source_tree": tree,
              "frontend_sha256": digest(frontend), "capture_driver_sha256": digest(__file__),
              "started_utc": datetime.now(timezone.utc).isoformat(), "build_complete": False}
    save(destination / "attempt.json", record)
    with (destination / "build.log").open("w") as log:
        subprocess.run(command, cwd=ROOT, env=environment, stdout=log, stderr=subprocess.STDOUT, check=True)
    after = sources(tree)
    assert before == after, "source changed during build"
    assert record["source_commit"] == output(["git", "rev-parse", "HEAD"])
    assert record["frontend_sha256"] == digest(frontend), "build frontend changed"
    save(destination / "sources-after.json", after)
    frozen = destination / "firmware"
    frozen.mkdir()
    for source in sorted(build.iterdir()):
        # A reused product directory can contain an older, separate socket
        # witness. This qualification records only the normal build's ABI.
        if source.name.startswith("socket-"):
            continue
        if source.is_file() and (source.suffix in (
                ".json", ".jsonl", ".txt", ".sha256", ".config", ".patch", ".c", ".rs", ".map", ".elf")
                or source.name in ("nxrs-nuttx-link", "abi-native.bin", "abi-native.o", "abi-rust.bin", "abi-rust.o")):
            shutil.copyfile(source, frozen / source.name)
    for name in ("nuttx/nuttx", "nuttx/nuttx.bin", "nuttx/nuttx.merged.bin", "nuttx/nuttx.map",
                 "nuttx/.config", "nuttx/include/nuttx/config.h", "nuttx/arch/xtensa/src/Make.dep"):
        source = build / name
        if not source.is_file() and args.kind == "product" and name == "nuttx/nuttx.merged.bin":
            continue
        target = frozen / name
        target.parent.mkdir(parents=True, exist_ok=True)
        shutil.copyfile(source, target)
    shutil.copyfile(frontend, destination / "nxrs-build")
    sections_text = output(["xtensa-esp32s3-elf-readelf", "-W", "-h", "-S", str(frozen / "nuttx/nuttx")])
    (frozen / "sections.txt").write_text(sections_text + "\n")
    symbols = output(["xtensa-esp32s3-elf-nm", "-S", "--size-sort", "--defined-only", str(frozen / "nuttx/nuttx")])
    (frozen / "sized-symbols.txt").write_text(symbols + "\n")
    sections = parse_sections(sections_text)
    sizes = esp_idf_section_accounting(sections)
    sizes.update(sections=sections, nuttx_bin_bytes=(frozen / "nuttx/nuttx.bin").stat().st_size)
    sizes["note"] = sizes["note"].replace("embassy.bin", "nuttx.bin").replace("merged image bootloader and ", "image headers and ")
    save(destination / "sizes.json", sizes)
    std = json.loads((frozen / "std-source.json").read_text())
    assert std["selected_source_matches"] is True
    compiler = {}
    for name, executable, flags in (("rustc", std["rustc"], ["-vV"]),
                                    ("cc", shutil.which("xtensa-esp32s3-elf-gcc"), ["--version"])):
        compiler[name] = {"sha256": digest(executable), "version": output([executable, *flags])}
    save(destination / "compiler.json", compiler)
    record["finished_utc"] = datetime.now(timezone.utc).isoformat()
    record["artifacts"] = {str(path.relative_to(destination)): digest(path)
                           for path in sorted(destination.rglob("*")) if path.is_file()}
    record["build_complete"] = True
    save(destination / "build.json", record)
    print(json.dumps({"kind": args.kind, "variant": args.variant,
                      "flash": sizes["loadbearing_flash_bytes"], "ram": sizes["resident_ram_bytes"],
                      "image": sizes["nuttx_bin_bytes"]}), flush=True)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("kind", choices=("fixture", "product"))
    parser.add_argument("variant", choices=("disabled", "enabled"))
    parser.add_argument("--build", type=Path, required=True)
    parser.add_argument("--output", type=Path, required=True)
    main(parser.parse_args())
