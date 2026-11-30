#!/usr/bin/env python3
"""Validate and compare two retained stacked product release builds.

Run with PYTHONPATH=tests after run.sh. Reuses repository image accounting;
does not build, execute firmware, or authorize a later std patch experiment.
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
    "baseline": ("ddc455aac1baeb3e993d7c8e16b7034806af356c",
                 "8a023e0d806e6a486e723a273ddd4e9845b51681",
                 "37ce3d8f4e7c109d0d08dd6009e964fa970e3b51"),
    "candidate": ("e2f6adc72df5044b6c2219feeff1be28158ff146",
                  "e166b482d2744ab0b666411d3c8e5bea204263f4",
                  "ddc455aac1baeb3e993d7c8e16b7034806af356c"),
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
)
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
    "Immutable PR523 stack before/after orbit aiding, using the unchanged CatM product "
    "profile with explicit immediate abort. This is not current-main integration. "
    "The earlier retained-panic pair is a separate policy measurement. This run "
    "establishes linked-image retention, target ABI and the static windowed-stack "
    "guard; runtime behavior under the new panic setting, heap/stack use, CPU time "
    "and physical timing remain unqualified. Named symbols and references are "
    "retention evidence, not causal attribution or projected patch savings."
)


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


def inspect_case(path, case):
    source = dict(line.split("=", 1) for line in (path / "source.txt").read_text().splitlines())
    require(source == dict(zip(("commit", "tree", "parents"), SOURCES[case])),
            f"{case}: unexpected immutable source identity")
    for name in ("source-before.status", "source-after.status"):
        require((path / name).read_bytes() == b"", f"{case}: source must be clean: {name}")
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
            "cargo_profile": app[0]["profile"], "artifact_sha256": checksums}


def compare(root):
    require((root / "matched-source-inputs.diff").read_bytes() == b"", "build/frontend source inputs differ")
    require((root / "source.diff").stat().st_size > 0, "missing before/after source diff")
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
    for name in ("architecture.log", "host-hal-boundaries.log"):
        require((root / "candidate" / name).stat().st_size > 0, f"missing source qualification: {name}")
    for record in measurements.values():
        record["metric_deltas"] = {key: record["metrics"][key] - measurements["baseline"]["metrics"][key]
                                   for key in METRICS}
    return {"schema_version": 1, "status": "matched", "scope": SCOPE,
            "command": COMMAND, "matched_input_sha256": {name: hashlib.sha256(data).hexdigest()
                                                         for name, data in matched.items()},
            "source_diff_sha256": digest(root / "source.diff"), "measurements": measurements}


def markdown(report):
    a, b = (report["measurements"][case] for case in SOURCES)
    lines = ["## GNSS stacked product release pair", "", SCOPE, "",
             "Matched source/build receipts, immediate-abort release policy, target ABI and windowed-stack gates passed.", "",
             "| Measurement (bytes) | Before aiding | After aiding | Change |", "| --- | ---: | ---: | ---: |"]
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
    lines += ["", "The retained ELF, map, symbols and .xt.prop-safe disassembly support the separate "
              "production-retention audit. This report does not decide or execute a std patch experiment.", "",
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
