#!/usr/bin/env python3
"""Freeze and compare this fixture's normal ESP32-S3 builds; no SDK caches copied."""
import argparse
import hashlib
import importlib.util
import json
from pathlib import Path
import re
import shutil
import struct
import subprocess


def digest(path):
    with path.open("rb") as stream:
        return hashlib.file_digest(stream, "sha256").hexdigest()


def save(path, value):
    path.write_text(json.dumps(value, indent=2) + "\n")


def freeze(args):
    repo, build, out = args.repo.resolve(), args.build.resolve(), args.out.resolve()
    if not args.captures.is_dir():
        raise ValueError("capture directory is missing")
    out.mkdir(parents=True, exist_ok=False)
    files = {}
    verified_inputs = 0

    def copy(path, relative):
        destination = out / relative
        destination.parent.mkdir(parents=True, exist_ok=True)
        before = digest(path)
        shutil.copyfile(path, destination)
        if digest(path) != before or digest(destination) != before:
            raise ValueError(f"artifact changed during retention: {path}")
        files[str(relative)] = before

    for path in build.iterdir():
        if path.is_file() and path.name != "nxrs-nuttx-link":
            copy(path, Path("firmware") / path.name)
    for name in ("nuttx", "nuttx.bin", "nuttx.merged.bin", "nuttx.map", ".config",
                 "include/nuttx/config.h", "arch/xtensa/src/Make.dep"):
        copy(build / "nuttx" / name, Path("firmware/nuttx") / name)
    for path in (build / "native-resources").rglob("*"):
        if path.is_file():
            copy(path, Path("firmware") / path.relative_to(build))
    for path in (build / "apps/examples/nxrs_std_app").iterdir():
        if path.is_file():
            copy(path, Path("firmware") / path.relative_to(build))
    for line in (build / "binaries.sha256").read_text().splitlines():
        expected, name = line.split(None, 1)
        path = Path(name)
        if digest(path) != expected:
            raise ValueError(f"normal binary receipt mismatch: {path}")
        relative = (Path("firmware") / path.relative_to(build) if path.is_relative_to(build)
                    else Path("source") / path.relative_to(repo))
        if str(relative) not in files:
            copy(path, relative)
    inputs = json.loads((build / ".nxrs-build-cache.json").read_text())["inputs"]
    for key, expected in inputs["build_inputs"].items():
        if key.endswith(":bytes"):
            path = repo / key[:-6]
            if digest(path) != expected:
                raise ValueError(f"prepared build input changed: {path}")
            copy(path, Path("source") / path.relative_to(repo))
            verified_inputs += 1
    application = Path(inputs["application"]).parent
    for base in (repo / "hal/time", application / "src"):
        for path in base.rglob("*"):
            if path.is_file() and "target" not in path.parts:
                copy(path, Path("source") / path.relative_to(repo))
    for name in ("Cargo.toml", "Cargo.lock", "build.rs"):
        if (application / name).is_file():
            copy(application / name, Path("source") / (application / name).relative_to(repo))
    for helper in inputs["helpers"]:
        path = Path(helper["path"])
        copy(path, Path("source") / path.relative_to(repo))
        for name in helper["headers"]:
            header = path.parent / name
            copy(header, Path("source") / header.relative_to(repo))
    for name in ("Cargo.toml", "Cargo.lock", "rust-toolchain.toml",
                 "tests/nuttx-std/esp32s3-time/slew.conf", "tests/profiles/esp32s3-time-sync.toml"):
        copy(repo / name, Path("source") / name)
    for name in ("arch/xtensa/src/esp32s3/esp32s3_timerisr.c", "arch/xtensa/src/esp32s3/Kconfig",
                 "sched/clock/clock_timekeeping.c", "sched/clock/clock_gettime.c",
                 "sched/clock/clock_settime.c", "include/sys/types.h"):
        copy(build / "nuttx" / name, Path("configured-native") / name)
    copy(args.log, "build.log")
    for path in args.captures.rglob("*"):
        if path.is_file():
            copy(path, Path("captures") / path.relative_to(args.captures))
    save(out / "retention.json", {
        "schema": 1, "label": args.label, "build_directory": str(build),
        "repository_directory": str(repo),
        "head": subprocess.check_output(["git", "rev-parse", "HEAD"], cwd=repo, text=True).strip(),
        "status": subprocess.check_output(["git", "status", "--short"], cwd=repo, text=True),
        "link_adapter_executable_sha256": digest(build / "nxrs-nuttx-link"),
        "build_inputs_verified": verified_inputs, "files": files,
        "limits": ["Selected artifacts, normal receipts, raw ABI witnesses and source snapshots retained.",
                   "SDK and Cargo caches are not retained; receipt hashes do not restore their files.",
                   "Source snapshot is after compilation; prepared inputs have their normal build fingerprints.",
                   "No heap/stack high-water measurement or full-product footprint claim."],
    })
    files["retention.json"] = digest(out / "retention.json")
    (out / "SHA256SUMS").write_text("".join(f"{value}  {name}\n" for name, value in sorted(files.items())))
    verify(out)
    return {"retained": str(out), "files": len(files)}


def elf(path):
    raw = path.read_bytes()
    if raw[:7] != b"\x7fELF\x01\x01\x01" or struct.unpack_from("<H", raw, 18)[0] != 94:
        raise ValueError("expected little-endian ELF32 Xtensa artifact")
    offset = struct.unpack_from("<I", raw, 32)[0]
    stride, count, strings = struct.unpack_from("<HHH", raw, 46)
    if stride != 40:
        raise ValueError("unexpected ELF section-header width")
    headers = [struct.unpack_from("<10I", raw, offset + i * stride) for i in range(count)]
    names_header = headers[strings]
    names = raw[names_header[4]:names_header[4] + names_header[5]]
    return raw, {names[h[0]:names.index(0, h[0])].decode(): h for h in headers}


def verify(root):
    manifest = json.loads((root / "retention.json").read_text())
    checksums = {}
    for line in (root / "SHA256SUMS").read_text().splitlines():
        expected, name = line.split(None, 1)
        if name in checksums:
            raise ValueError(f"duplicate retained checksum: {name}")
        checksums[name] = expected
        path = (root / name).resolve()
        if not path.is_relative_to(root.resolve()) or digest(path) != expected:
            raise ValueError(f"retained checksum mismatch: {name}")
    if checksums != {**manifest["files"], "retention.json": digest(root / "retention.json")}:
        raise ValueError("retained checksum inventory differs from manifest")
    firmware = root / "firmware"
    cache = json.loads((firmware / ".nxrs-build-cache.json").read_text())
    for name, expected in manifest["files"].items():
        if name.startswith("firmware/"):
            recorded = cache["files"].get(name[len("firmware/"):] + ":bytes")
            if recorded is not None and recorded != expected:
                raise ValueError(f"normal build output mismatch: {name}")
    for key, expected in cache["inputs"]["build_inputs"].items():
        if key.endswith(":bytes") and digest(root / "source" / key[:-6]) != expected:
            raise ValueError(f"prepared source input mismatch: {key}")
    repository = Path(manifest["repository_directory"])
    for helper in cache["inputs"]["helpers"]:
        path = root / "source" / Path(helper["path"]).relative_to(repository)
        if digest(path) != helper["sha256"]:
            raise ValueError(f"native helper source mismatch: {path}")
        for name, expected in helper["headers"].items():
            if digest(path.parent / name) != expected:
                raise ValueError(f"native helper header mismatch: {name}")
    for line in (firmware / "binaries.sha256").read_text().splitlines():
        expected, name = line.split(None, 1)
        original = Path(name)
        build, repo = Path(manifest["build_directory"]), Path(manifest["repository_directory"])
        retained = (firmware / original.relative_to(build) if original.is_relative_to(build)
                    else root / "source" / original.relative_to(repo))
        if digest(retained) != expected:
            raise ValueError(f"normal binary receipt mismatch: {name}")
    report = json.loads((firmware / "abi-report.json").read_text())
    if not report["probe_abi_compatible"] or report["errors"]:
        raise ValueError("normal ABI gate did not pass")
    if report["config_sha256"] != digest(firmware / "nuttx/.config"):
        raise ValueError("ABI report/configuration mismatch")
    for side in ("native", "rust"):
        raw, sections = elf(firmware / f"abi-{side}.o")
        section = sections[".nxrs_abi"]
        values = raw[section[4]:section[4] + section[5]]
        expected = (firmware / f"abi-{side}.bin").read_bytes()
        if values != expected or len(values) != 4 * len(report["checks"]):
            raise ValueError("raw ABI witness mismatch")
        observed = struct.unpack("<" + "I" * len(report["checks"]), values)
        if list(observed) != [check[side] for check in report["checks"]]:
            raise ValueError("ABI report does not match native/Rust object values")
    return manifest


def measure(root, mapper):
    _, headers = elf(root / "firmware/nuttx/nuttx")
    allocated = {name: h for name, h in headers.items() if h[2] & 2 and h[5]}
    physical = {name: h for name, h in allocated.items() if "dummy" not in name}
    if any(not name.startswith((".iram", ".dram", ".rtc", ".flash", ".noinit")) for name in physical):
        raise ValueError("unknown allocated section")
    flash = {name: h[5] for name, h in physical.items() if h[1] != 8}
    ram = {name: h[5] for name, h in physical.items() if not name.startswith(".flash")}
    sections, entries = mapper.read_map((root / "firmware/nuttx/nuttx.map").read_text())
    for name, header in physical.items():
        if sections[name] != (header[3], header[5]):
            raise ValueError(f"ELF/map mismatch: {name}")
    objects = mapper.account(sections, entries, list(physical))
    for name, header in physical.items():
        if sum(value.get(name, 0) for value in objects.values()) != header[5]:
            raise ValueError(f"map ownership does not reconcile: {name}")
    image_bytes = (root / "firmware/nuttx/nuttx.bin").stat().st_size
    return {"allocated_flash_bytes": sum(flash.values()), "resident_ram_bytes": sum(ram.values()),
            "image_file_bytes": image_bytes, "image_layout_overhead_bytes": image_bytes - sum(flash.values()),
            "flash_sections": flash, "ram_sections": ram, "object_sections": objects,
            "excluded_aliases": {name: h[5] for name, h in allocated.items() if name not in physical}}


def compare(args):
    roots = [args.before.resolve(), args.after.resolve()]
    manifests = [verify(root) for root in roots]
    cache = [json.loads((root / "firmware/.nxrs-build-cache.json").read_text())["inputs"] for root in roots]
    changed = sorted(key for key in cache[0].keys() | cache[1].keys() if cache[0].get(key) != cache[1].get(key))
    if set(changed) - {"configuration", "profile", "profile_input_fingerprint"}:
        raise ValueError(f"unexpected matched-input changes: {changed}")
    for key in ("configuration", "profile"):
        before, after = cache[0][key].copy(), cache[1][key].copy()
        if key == "configuration":
            for symbol in ("CLOCK_ADJTIME", "CLOCK_TIMEKEEPING"):
                before.pop(symbol, None)
                after.pop(symbol, None)
        else:
            before.pop("kconfig")
            after.pop("kconfig")
        if before != after:
            raise ValueError(f"unexpected {key} changes")
    native_configs = [dict(re.findall(r"^CONFIG_(\w+)=(.*)$",
                      (root / "firmware/nuttx/.config").read_text(), re.M)) for root in roots]
    for symbol in ("CLOCK_TIMEKEEPING", "CLOCK_ADJTIME"):
        if native_configs[0].get(symbol, "n") != "n" or native_configs[1].get(symbol) != "y":
            raise ValueError(f"expected disabled-to-enabled pair for {symbol}")
    config_delta = {name: [native_configs[0].get(name), native_configs[1].get(name)]
                    for name in sorted(native_configs[0].keys() | native_configs[1].keys())
                    if native_configs[0].get(name) != native_configs[1].get(name)}
    if set(config_delta) - {"CLOCK_TIMEKEEPING", "CLOCK_ADJTIME", "CLOCK_ADJTIME_PERIOD_MS",
                            "CLOCK_ADJTIME_SLEWLIMIT_PPM"}:
        raise ValueError(f"unexpected effective native configuration changes: {config_delta}")
    contexts = [json.loads((root / "firmware/native-context.json").read_text()) for root in roots]
    for key in ("cc", "ar", "cflags", "target"):
        if contexts[0][key] != contexts[1][key]:
            raise ValueError(f"native compile context changed: {key}")
    sources = [{name: value for name, value in m["files"].items() if name.startswith("source/")}
               for m in manifests]
    if sources[0] != sources[1]:
        raise ValueError("retained source snapshots differ")
    spec = importlib.util.spec_from_file_location("image_size", args.repo / "tools/esp32s3-image-size.py")
    mapper = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(mapper)

    def owner_key(_name, owner, *_):
        match = re.search(r"([^/\s]+\.a)\(([^)]+)\)", owner)
        return f"{match[1]}({match[2]})" if match else Path(owner).name

    mapper.component = owner_key
    before, after = [measure(root, mapper) for root in roots]
    object_deltas = {}
    for owner in before["object_sections"].keys() | after["object_sections"].keys():
        old, new = before["object_sections"].get(owner, {}), after["object_sections"].get(owner, {})
        changes = {name: new.get(name, 0) - old.get(name, 0) for name in sorted(old.keys() | new.keys())
                   if new.get(name, 0) != old.get(name, 0)}
        if changes:
            object_deltas[owner] = {"sections": changes,
                "flash_bytes": sum(value for name, value in changes.items() if name in before["flash_sections"].keys() | after["flash_sections"].keys()),
                "ram_bytes": sum(value for name, value in changes.items() if name in before["ram_sections"].keys() | after["ram_sections"].keys())}
    for metric in ("flash_bytes", "ram_bytes"):
        total = "allocated_flash_bytes" if metric == "flash_bytes" else "resident_ram_bytes"
        if sum(value[metric] for value in object_deltas.values()) != after[total] - before[total]:
            raise ValueError(f"object deltas do not reconcile: {metric}")
    return {"schema": 1, "before": before, "after": after,
            "delta": {name: after[name] - before[name] for name in
                      ("allocated_flash_bytes", "resident_ram_bytes", "image_file_bytes", "image_layout_overhead_bytes")},
            "changed_prepared_input_keys": changed, "native_configuration_delta": config_delta,
            "retained_source_snapshots_identical": True,
            "object_deltas": dict(sorted(object_deltas.items())),
            "inputs": {root.name: {"retention_sha256": digest(root / "retention.json"),
                                  "elf_sha256": digest(root / "firmware/nuttx/nuttx"),
                                  "image_sha256": digest(root / "firmware/nuttx/nuttx.bin"),
                                  "merged_image_sha256": digest(root / "firmware/nuttx/nuttx.merged.bin"),
                                  "normal_receipt_sha256": digest(root / "firmware/.nxrs-build-cache.json")}
                       for root in roots},
            "accounting_source_sha256": digest(args.repo / "tools/esp32s3-image-size.py"),
            "limits": ["Minimal identical consumer; not Motion Tracker or a separately removable feature cost.",
                       "Allocated physical ranges counted once; dummy aliases and ELF debug bytes excluded.",
                       "Resident static RAM includes IRAM code and initialized data; no heap or stack peak measured.",
                       "Map ownership is retained object/range attribution; LTO/inlining prevents exact source budgets.",
                       "SDK/cache inputs are compared by normal-receipt identities, not restored from this bundle."]}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--repo", type=Path, default=Path.cwd())
    sub = parser.add_subparsers(dest="command", required=True)
    retain = sub.add_parser("freeze")
    for option in ("build", "out", "log", "captures"):
        retain.add_argument("--" + option, type=Path, required=True)
    retain.add_argument("--label", required=True)
    comparison = sub.add_parser("compare")
    for option in ("before", "after", "out"):
        comparison.add_argument("--" + option, type=Path, required=True)
    verification = sub.add_parser("verify")
    verification.add_argument("--retained", type=Path, required=True)
    args = parser.parse_args()
    if args.command == "verify":
        manifest = verify(args.retained.resolve())
        result = {"verified": str(args.retained), "files": len(manifest["files"])}
    elif args.command == "compare":
        result = compare(args)
        save(args.out, result)
        result = {"comparison": str(args.out), "delta": result["delta"]}
    else:
        result = freeze(args)
    print(json.dumps(result, indent=2))


if __name__ == "__main__":
    main()
