#!/usr/bin/env python3
"""Validate and compare the immutable GNSS aiding cleanup release pair.

Run with PYTHONPATH=tests after run.sh. Reuses repository image accounting;
does not build or execute firmware. Runtime qualification is a separate CI job.
"""
import argparse
import hashlib
import json
from pathlib import Path
import re
import shlex
import struct
import sys

from rtos_harness.images import esp_idf_section_accounting, parse_sections


SOURCES = {
    "baseline": ("e2f6adc72df5044b6c2219feeff1be28158ff146",
                 "e166b482d2744ab0b666411d3c8e5bea204263f4",
                 "ddc455aac1baeb3e993d7c8e16b7034806af356c"),
    "candidate": ("e54f1fc6abc2959056d0f47c40fc16470fc2688a", "041a7a2bae6489423313d3b83889ae3057937bb5",
                  "e2f6adc72df5044b6c2219feeff1be28158ff146"),
}
SOURCE_FILES = {
    "app/motion-tracker/src/communications/aiding.rs": (
        "a2164345befdaa2ef9ccea36a84b84dc5c49213ca47fbf6f9093bc88b6cfb3af",
        "bb1d23811c757f05c34d6d86965e485cc71b657e82c50b905f855bfb323093ca"),
    "service/navigation/src/aiding/artifact.rs": (
        "99d128f4b28fa66ea9da44b7f8a643b0a59bef4504273fcbcb6fe9bc65789b05",
        "b7adee09bb020f771bcdfcc831abfc4efe5d29ce4edbb5ddf72bbc1ca9507b23"),
}
MATCHED = (
    "checkout-path.txt", "commands.txt", "submodules.txt", "resolved.config",
    "resolved-profile.json", "provider-selection.json", "native-context.json",
    "kconfig-requests.json", "downloads.sha256", "std-patch.json", "std-source.json",
    "xtensa-esp32s3-nuttx.json", "xtensa-bare-target.json", "board-source.json",
    "nuttx-patches.json", "nuttx-apps-patches.json", "esp-hal-patches.json",
)
ARTIFACTS = (
    "nuttx/nuttx", "nuttx/nuttx.bin", "nuttx/nuttx.map", "nuttx/.config",
    "sections.txt", "symbols-demangled.txt", "disassembly.txt", "rust-relocations.txt", "windowed-stack.txt",
    "source.txt", "source-tree.txt", "source-before.status", "source-after.status",
    "abi-report.json", "cargo-messages.jsonl", "provenance.txt", "binaries.sha256",
    "app-tests.log", "navigation-tests.log", "architecture.log", "host-architecture.log",
    "host-hal-boundaries.log", "host-checks.txt",
) + tuple("source/" + name for name in SOURCE_FILES)
COMMAND = [
    "cargo", "nxrs", "build", "--app", "motion-tracker", "--profile",
    "m5stack-cores3-stamp-catm", "--trace-only-backtrace", "--panic-immediate-abort",
    "--out", "target/gnss-std-production-build", "--clean",
]
METRICS = {
    "loadbearing_flash_bytes": "Linked flash",
    "resident_ram_bytes": "Static RAM",
    "unpadded_image_bytes": "Unpadded nuttx.bin",
}
WINDOWED_PASS = "PASS: linked windowed Rust functions use no arithmetic stack-pointer updates"
SCOPE = (
    "Original orbit-aiding product versus the exact two-file outlining and state-borrowing "
    "cleanup, built from clean immutable commits with the unchanged CatM profile and "
    "explicit immediate abort. Both images are rebuilt in this run at the same checkout "
    "and output paths. This report establishes host regression checks, linked image "
    "sizes, target ABI and the static windowed-stack guard. Emulated runtime behavior "
    "is reported by the separate runtime job; physical timing and peak heap/stack "
    "remain outside this release comparison. It makes no cross-run panic-policy claim."
)
HOST_PASS = "PASS: rustfmt, application, navigation aiding, architecture and host boundary checks"


def require(condition, message):
    if not condition:
        raise ValueError(message)


def digest(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()


def read_json(path):
    return json.loads(path.read_text())


def checksum_records(path):
    rows = {}
    for line in path.read_text().splitlines():
        match = re.fullmatch(r"([0-9a-f]{64}) [ *](.+)", line)
        require(match is not None, f"invalid checksum row: {path.name}")
        value, name = match.groups()
        require(name not in rows or rows[name] == value, f"conflicting checksum: {name}")
        rows[name] = value
    require(rows, f"empty checksum manifest: {path.name}")
    return rows


def provenance(path, case):
    lines = (path / "provenance.txt").read_text().splitlines()
    expected = {
        "nxrs": SOURCES[case][0], "nxrs_dirty": "no", "size_optimized": "1",
        "trace_only_backtrace": "1", "panic_immediate_abort": "1",
        "target": "xtensa-esp32s3-nuttx", "platform": "m5stack-cores3-stamp-catm",
        "app_package": "nxrs-motion-tracker", "abi_profile": "active",
    }
    for key, value in expected.items():
        require([line[len(key) + 1:] for line in lines if line.startswith(key + "=")] == [value],
                f"{case}: provenance {key} must be {value}")
    return [line for line in lines if not line.startswith("nxrs=")]


def source_tree(path):
    rows = {}
    for line in (path / "source-tree.txt").read_text().splitlines():
        match = re.fullmatch(r"([0-7]{6}) (blob|commit) ([0-9a-f]{40})\t(.+)", line)
        require(match is not None, "invalid retained Git tree row")
        mode, kind, identity, name = match.groups()
        require(name not in rows, f"duplicate source path: {name}")
        rows[name] = (mode, kind, identity)
    require(rows, "empty retained source tree")
    return rows


def host_checks(path, case):
    require((path / "host-checks.txt").read_text().strip() == HOST_PASS,
            f"{case}: host checks did not all complete")
    require("PASS:" in (path / "architecture.log").read_text(),
            f"{case}: architecture audit did not pass")
    counts = {}
    for name in ("app-tests.log", "navigation-tests.log"):
        matches = re.findall(r"test result: ok\. (\d+) passed; 0 failed;", (path / name).read_text())
        require(len(matches) == 1 and int(matches[0]) > 0, f"{case}: no passing test suite: {name}")
        counts[name] = int(matches[0])
    for name in ("host-architecture.log", "host-hal-boundaries.log"):
        log = (path / name).read_text()
        matches = re.findall(r"Ran (\d+) tests? in [^\n]+\n\nOK\b", log)
        require(len(matches) == 1 and int(matches[0]) > 0, f"{case}: no passing host suite: {name}")
        counts[name] = int(matches[0])
    return counts


def inspect_case(path, case):
    source = dict(line.split("=", 1) for line in (path / "source.txt").read_text().splitlines())
    require(source == dict(zip(("commit", "tree", "parents"), SOURCES[case])),
            f"{case}: unexpected immutable source identity")
    for name in ("source-before.status", "source-after.status"):
        require((path / name).read_bytes() == b"", f"{case}: source must be clean: {name}")
    tree = source_tree(path)
    for name, hashes in SOURCE_FILES.items():
        data = (path / "source" / name).read_bytes()
        identity = hashlib.sha1(b"blob " + str(len(data)).encode() + b"\0" + data).hexdigest()
        require(tree.get(name) == ("100644", "blob", identity),
                f"{case}: retained source does not match Git tree: {name}")
        require(hashlib.sha256(data).hexdigest() == hashes[case == "candidate"],
                f"{case}: source differs from reviewed two-file cleanup: {name}")
    qualification = host_checks(path, case)
    checksums = checksum_records(path / "artifacts.sha256")
    require(set(checksums) == set(ARTIFACTS), f"{case}: artifact inventory differs")
    for name in ARTIFACTS:
        require(digest(path / name) == checksums[name], f"{case}: changed artifact: {name}")
        if not name.endswith(".status"):
            require((path / name).stat().st_size > 0, f"{case}: empty artifact: {name}")
    for name, value in checksum_records(path / "binaries.sha256").items():
        for suffix in ("nuttx/nuttx", "nuttx/nuttx.bin"):
            if name.endswith("/" + suffix):
                require(value == digest(path / suffix), f"{case}: frontend binary receipt mismatch: {suffix}")
    recorded = checksum_records(path / "binaries.sha256")
    require(all(sum(name.endswith("/" + suffix) for name in recorded) == 1
                for suffix in ("nuttx/nuttx", "nuttx/nuttx.bin")), f"{case}: binary receipts missing")
    require((path / "nuttx/.config").read_bytes() == (path / "resolved.config").read_bytes(),
            f"{case}: retained effective configurations differ")
    require((path / "windowed-stack.txt").read_text().strip() == WINDOWED_PASS,
            f"{case}: windowed-stack gate did not pass")
    abi = read_json(path / "abi-report.json")
    require(abi.get("errors") == [] and abi.get("target") == "xtensa-esp32s3-nuttx",
            f"{case}: target ABI gate did not pass")
    for key, name in (("config_sha256", "resolved.config"), ("target_spec_sha256", "xtensa-esp32s3-nuttx.json")):
        require(abi.get(key) == digest(path / name), f"{case}: ABI receipt is stale: {name}")
    require(read_json(path / "std-source.json").get("selected_source_matches") is True,
            f"{case}: compiler std source was not verified")
    require(read_json(path / "link-reuse.json").get("reused") is False, f"{case}: expected a fresh link")
    selection = read_json(path / "provider-selection.json")
    require(selection.get("diagnostic_features") == [], f"{case}: diagnostic features enabled")
    profile = read_json(path / "resolved-profile.json")
    require(profile.get("cli_overlays") == [] and profile["data"].get("build") == {
        "size-optimized": True, "trace-only-backtrace": True}, f"{case}: product profile was changed")
    artifacts = [read_json_line for line in (path / "cargo-messages.jsonl").read_text().splitlines()
                 if (read_json_line := json.loads(line)).get("reason") == "compiler-artifact"]
    require(all("probe" not in row.get("features", []) for row in artifacts), f"{case}: probe feature retained")
    app = [row for row in artifacts if row.get("target", {}).get("name") == "motion-tracker"
           and row.get("target", {}).get("kind") == ["bin"]]
    require(len(app) == 1 and app[0].get("features") == [] and app[0].get("fresh") is False,
            f"{case}: expected one freshly compiled product binary without extra features")
    require(app[0].get("profile") == {"opt_level": "s", "debuginfo": 0, "debug_assertions": False,
                                    "overflow_checks": False, "test": False}, f"{case}: wrong Cargo release policy")
    header = (path / "nuttx/nuttx").read_bytes()[:20]
    require(header[:6] == b"\x7fELF\x01\x01" and struct.unpack_from("<HH", header, 16) == (2, 94),
            f"{case}: final ELF must be a little-endian Xtensa executable")
    text = (path / "sections.txt").read_text()
    require("Tensilica Xtensa" in text and re.search(r"Type:\s+EXEC\b", text), f"{case}: wrong section report target")
    sections = parse_sections(text)
    allocated = [row for row in sections if "A" in row["flags"]]
    require(len({row["name"] for row in allocated}) == len(allocated), f"{case}: duplicate allocated sections")
    accounting = esp_idf_section_accounting(sections)
    metrics = {key: accounting[key] for key in METRICS if key != "unpadded_image_bytes"}
    metrics["unpadded_image_bytes"] = (path / "nuttx/nuttx.bin").stat().st_size
    require(all(value > 0 for value in metrics.values()), f"{case}: empty measurements")
    return {"source": source, "metrics": metrics, "allocated_sections": allocated,
            "excluded_dummy_padding": accounting["excluded_dummy_padding"],
            "excluded_iram_aliases": accounting["excluded_iram_aliases"],
            "cargo_profile": app[0]["profile"], "host_test_counts": qualification,
            "artifact_sha256": checksums}


def compare(root):
    require((root / "matched-source-inputs.diff").read_bytes() == b"", "build/frontend source inputs differ")
    require((root / "source.diff").stat().st_size > 0, "missing before/after source diff")
    require((root / "changed-files.txt").read_text() == "".join(f"M\t{name}\n" for name in SOURCE_FILES),
            "source diff must modify exactly the two reviewed Rust files")
    trees = [source_tree(root / case) for case in SOURCES]
    changed = {name for name in trees[0].keys() | trees[1].keys()
               if trees[0].get(name) != trees[1].get(name)}
    require(changed == set(SOURCE_FILES), "retained Git trees differ outside the two reviewed source files")
    before = root / "baseline"
    matched = {name: (before / name).read_bytes() for name in MATCHED}
    require(all(matched.values()), "matched input files must not be empty")
    commands = matched["commands.txt"].decode().splitlines()
    require(len(commands) == 2 and commands[0] == "cargo nxrs fetch tls"
            and shlex.split(commands[1]) == COMMAND, "unexpected measurement command")
    reference = provenance(before, "baseline")
    measurements = {}
    for case in SOURCES:
        path = root / case
        for name, data in matched.items():
            require((path / name).read_bytes() == data, f"{case}: unmatched input: {name}")
        require(provenance(path, case) == reference, f"{case}: unmatched non-source provenance")
        measurements[case] = inspect_case(path, case)
    require(measurements["baseline"]["host_test_counts"] == measurements["candidate"]["host_test_counts"],
            "host regression suites did not exercise equal test counts")
    for record in measurements.values():
        record["metric_deltas"] = {key: record["metrics"][key] - measurements["baseline"]["metrics"][key]
                                   for key in METRICS}
    return {"schema_version": 1, "status": "matched", "scope": SCOPE,
            "command": COMMAND, "matched_input_sha256": {name: hashlib.sha256(data).hexdigest()
                                                         for name, data in matched.items()},
            "source_diff_sha256": digest(root / "source.diff"), "measurements": measurements}


def markdown(report):
    a, b = (report["measurements"][case] for case in SOURCES)
    lines = ["## GNSS aiding cleanup release pair", "", SCOPE, "",
             "Exact two-file source guard, host suites, 17 matched input receipts, immediate-abort release policy, "
             "target ABI and windowed-stack gates passed.", "",
             "| Measurement (bytes) | Original aiding | Cleanup | Change |", "| --- | ---: | ---: | ---: |"]
    for key, label in METRICS.items():
        old, new = a["metrics"][key], b["metrics"][key]
        lines.append(f"| {label} | {old:,} | {new:,} | {new - old:+,} |")
    lines += ["", "### Changed allocated sections", "",
              "These rows include NOBITS, linker padding and aliases; the image metrics above use "
              "the existing accounting exclusions.", "",
              "| Section | Before | After | Change |", "| --- | ---: | ---: | ---: |"]
    old_sections = {row["name"]: row["size"] for row in a["allocated_sections"]}
    new_sections = {row["name"]: row["size"] for row in b["allocated_sections"]}
    for name in sorted(old_sections.keys() | new_sections.keys()):
        old, new = old_sections.get(name, 0), new_sections.get(name, 0)
        if old != new:
            lines.append(f"| `{name}` | {old:,} | {new:,} | {new - old:+,} |")
    lines += ["", "The retained ELF, map, symbols and .xt.prop-safe disassembly support the existing "
              "read-only accounting calculation. Named function changes include inlined code and do not "
              "isolate a language or library cost.", "",
              f"Before: `{SOURCES['baseline'][0]}`. After: `{SOURCES['candidate'][0]}`.", ""]
    return "\n".join(lines)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("evidence_root", type=Path)
    root = parser.parse_args().evidence_root.resolve()
    if not root.is_dir():
        parser.error("evidence_root must be an existing directory")
    try:
        report = compare(root)
    except (OSError, ValueError, KeyError, TypeError, struct.error) as error:
        (root / "comparison.json").write_text(json.dumps({"schema_version": 1, "status": "error", "error": str(error)}, indent=2) + "\n")
        print(f"comparison refused: {error}", file=sys.stderr)
        return 1
    (root / "comparison.json").write_text(json.dumps(report, indent=2) + "\n")
    print(markdown(report), end="")
    return 0


if __name__ == "__main__":
    sys.exit(main())
