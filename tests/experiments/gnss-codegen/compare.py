#!/usr/bin/env python3
"""Compare four retained GNSS code-generation controls, without building them.

Run with PYTHONPATH=tests beside variant.py. Each evidence-root child named
current, outlined, borrowed or combined contains the files in MATCHED_INPUTS,
provenance.txt, abi-report.json, sections.txt (readelf -W -h -S),
symbols-demangled.txt (nm -S --size-sort --demangle), nuttx/nuttx.bin,
source.txt (git show's commit= record), source-identity.json (variant.py output),
source.diff (identity.patch, not git diff), and source/<path> copies of both
files in variant.EXPECTED. source-git.diff and source-after.diff retain the
identical git diff before/after the build. Only comparison.json is written.
"""
import argparse
import difflib
import json
import re
import sys
from pathlib import Path

import variant
from rtos_harness.images import esp_idf_section_accounting, parse_sections


BASE_HEAD = "e2f6adc72df5044b6c2219feeff1be28158ff146"
CASES = ("current", "outlined", "borrowed", "combined")
MATCHED_INPUTS = (
    "checkout-path.txt", "commands.txt", "submodules.txt", "resolved.config",
    "downloads.sha256", "std-patch.json", "xtensa-esp32s3-nuttx.json",
)
METRICS = {
    "loadbearing_flash_bytes": "Linked flash",
    "resident_ram_bytes": "Static RAM",
    "unpadded_image_bytes": "Unpadded nuttx.bin",
}
SYMBOLS = {
    "communications::serve": "nxrs_motion_tracker::communications::serve",
    "ArtifactDownload::poll": "navigation::aiding::artifact::ArtifactDownload::poll",
    "ArtifactCache::save": "navigation::aiding::artifact::ArtifactCache::save",
    "ArtifactCache::load": "navigation::aiding::artifact::ArtifactCache::load",
}
NM_ROW = re.compile(r"^\s*([0-9a-fA-F]+)\s+([0-9a-fA-F]+)\s+([A-Za-z?])\s+(.+?)\s*$")
SCOPE = (
    "Pinned base commit plus validated experimental source overlays; this is not "
    "clean source-tree equivalence. Symbol bytes may move between functions and "
    "are not net image savings or an attribution to a language/runtime."
)


def require(condition, message):
    if not condition:
        raise ValueError(message)


def read_json(path):
    return json.loads(path.read_text())


def source_identity(path, case, original):
    records = [line[7:] for line in (path / "source.txt").read_text().splitlines()
               if line.startswith("commit=")]
    require(records == [BASE_HEAD], f"{case}: source.txt must identify base commit {BASE_HEAD}")
    identity = read_json(path / "source-identity.json")
    require(identity.get("base_head") == BASE_HEAD, f"{case}: wrong source-identity base_head")
    require(identity.get("case") == case, f"{case}: wrong source-identity case")
    expected = variant.transformed(original, case)
    expected_paths = {
        "current": set(), "outlined": {variant.ARTIFACT},
        "borrowed": {variant.AIDING}, "combined": set(variant.EXPECTED),
    }[case]
    files, diff = [], []
    for relative in variant.EXPECTED:
        before, after = original[relative], expected[relative]
        require((path / "source" / relative).read_bytes() == after,
                f"{case}: post-overlay source differs from the defined control: {relative}")
        files.append({"path": relative, "before_sha256": variant.sha256(before),
                      "after_sha256": variant.sha256(after), "changed": before != after})
        diff.extend(difflib.unified_diff(
            before.decode().splitlines(keepends=True), after.decode().splitlines(keepends=True),
            fromfile="a/" + relative, tofile="b/" + relative))
    require({item["path"] for item in files if item["changed"]} == expected_paths,
            f"{case}: unexpected changed source paths")
    require(identity.get("files") == files, f"{case}: per-file SHA manifest differs")
    patch = "".join(diff)
    require(identity.get("patch") == patch, f"{case}: identity patch differs from the defined control")
    patch_sha = variant.sha256(patch.encode())
    require(identity.get("patch_sha256") == patch_sha, f"{case}: identity patch SHA differs")
    require((path / "source.diff").read_bytes() == patch.encode(),
            f"{case}: source.diff differs from variant.py's canonical patch")
    git_diff = (path / "source-git.diff").read_bytes()
    require(git_diff == (path / "source-after.diff").read_bytes(),
            f"{case}: source git diff changed during the build")
    require(bool(git_diff) == bool(expected_paths), f"{case}: unexpected empty/nonempty source git diff")
    git_paths = []
    for line in git_diff.decode().splitlines():
        if line.startswith("diff --git "):
            fields = line.split()
            require(len(fields) == 4 and fields[2].startswith("a/")
                    and fields[3] == "b/" + fields[2][2:], f"{case}: unexpected git diff header")
            git_paths.append(fields[2][2:])
    require(set(git_paths) == expected_paths and len(git_paths) == len(expected_paths),
            f"{case}: unexpected git diff paths")
    return {"base_head": BASE_HEAD, "patch_sha256": patch_sha,
            "git_diff_sha256": variant.sha256(git_diff),
            "changed_paths": sorted(expected_paths), "files": files}


def provenance(path, case):
    lines = (path / "provenance.txt").read_text().splitlines()
    expected = {"nxrs": BASE_HEAD, "nxrs_dirty": "no" if case == "current" else "yes"}
    for key, value in expected.items():
        values = [line[len(key) + 1:] for line in lines if line.startswith(key + "=")]
        require(values == [value], f"{case}: provenance {key} must be {value}")
    return expected, [line for line in lines if not line.startswith(("nxrs=", "nxrs_dirty="))]


def whole_function(name, stem):
    # GNU's Rust demangler can put the impl type in angle brackets.
    for owner in ("ArtifactDownload", "ArtifactCache"):
        qualified = "navigation::aiding::artifact::" + owner
        name = name.replace("<" + qualified + ">", qualified)
    name = re.sub(r"::h[0-9a-f]{16}$", "", name)
    if name == stem:
        return True
    if not name.startswith(stem + "::<"):
        return False
    # A nested closure/helper after the generic arguments is not the whole fn.
    suffix = name[len(stem) + 2:]
    depth = 0
    for index, char in enumerate(suffix):
        if char == "<":
            depth += 1
        elif char == ">" and (index == 0 or suffix[index - 1] != "-"):
            depth -= 1
            if depth == 0:
                return index == len(suffix) - 1
    return False


def symbol_sizes(text, case):
    selected = {key: [] for key in SYMBOLS}
    for line in text.splitlines():
        match = NM_ROW.match(line)
        if not match:
            continue
        address, size, kind, name = match.groups()
        if kind not in "tTwW" or int(size, 16) == 0:
            continue
        for key, stem in SYMBOLS.items():
            if whole_function(name, stem):
                selected[key].append({"name": name, "address": int(address, 16),
                                      "size_bytes": int(size, 16), "type": kind})
    require(selected["communications::serve"], f"{case}: whole communications::serve definition missing")
    if case in ("outlined", "combined"):
        for key in tuple(SYMBOLS)[1:]:
            require(selected[key], f"{case}: expected outlined definition missing: {key}")
    return {key: {"present": bool(rows), "definitions": rows,
                  "emitted_bytes": sum(size for _, size in
                                       {(row["address"], row["size_bytes"]) for row in rows})}
            for key, rows in selected.items()}


def compare(root):
    require(variant.BASE_HEAD == BASE_HEAD, "variant.py uses a different base commit")
    current = root / "current"
    original = {relative: (current / "source" / relative).read_bytes()
                for relative in variant.EXPECTED}
    for relative, expected_sha in variant.EXPECTED.items():
        require(variant.sha256(original[relative]) == expected_sha,
                f"current: source is not the pinned input: {relative}")
    matched = {name: (current / name).read_bytes() for name in MATCHED_INPUTS}
    require(all(matched.values()), "matched build-input files must not be empty")
    _, reference_provenance = provenance(current, "current")
    measurements = {}
    for case in CASES:
        path = root / case
        for name, reference in matched.items():
            require((path / name).read_bytes() == reference, f"{case}: unmatched input: {name}")
        source = source_identity(path, case, original)
        source_fields, rest = provenance(path, case)
        require(rest == reference_provenance, f"{case}: unmatched non-source build provenance")
        abi = read_json(path / "abi-report.json")
        require(abi.get("errors") == [], f"{case}: ABI errors must be an explicitly empty list")
        require(abi.get("target") == "xtensa-esp32s3-nuttx", f"{case}: wrong ABI target")
        section_text = (path / "sections.txt").read_text()
        require("Tensilica Xtensa" in section_text and re.search(r"Type:\s+EXEC\b", section_text),
                f"{case}: sections.txt must describe the final Xtensa executable")
        sections = parse_sections(section_text)
        accounting = esp_idf_section_accounting(sections)
        allocated = [section for section in sections if "A" in section["flags"]]
        require(len({s["name"] for s in allocated}) == len(allocated),
                f"{case}: duplicate allocated section names")
        metrics = {key: accounting[key] for key in METRICS if key != "unpadded_image_bytes"}
        metrics["unpadded_image_bytes"] = (path / "nuttx/nuttx.bin").stat().st_size
        require(all(value > 0 for value in metrics.values()), f"{case}: empty size measurement")
        measurements[case] = {
            "source": source, "source_provenance": source_fields, "abi_errors": abi["errors"],
            "metrics": metrics, "allocated_sections": allocated,
            "excluded_dummy_padding": accounting["excluded_dummy_padding"],
            "excluded_iram_aliases": accounting["excluded_iram_aliases"],
            "symbols": symbol_sizes((path / "symbols-demangled.txt").read_text(), case),
            "evidence_sha256": {name: variant.sha256((path / name).read_bytes()) for name in
                                ("abi-report.json", "sections.txt", "symbols-demangled.txt", "nuttx/nuttx.bin")},
        }
    baseline = measurements["current"]
    baseline_sections = {s["name"]: s["size"] for s in baseline["allocated_sections"]}
    for measured in measurements.values():
        measured["metric_deltas"] = {key: measured["metrics"][key] - baseline["metrics"][key]
                                     for key in METRICS}
        sizes = {s["name"]: s["size"] for s in measured["allocated_sections"]}
        measured["allocated_section_deltas"] = {
            name: sizes.get(name, 0) - baseline_sections.get(name, 0)
            for name in sorted(sizes.keys() | baseline_sections.keys())}
        for key, symbol in measured["symbols"].items():
            symbol["emitted_bytes_delta"] = symbol["emitted_bytes"] - baseline["symbols"][key]["emitted_bytes"]
    return {"schema_version": 1, "status": "matched", "base_head": BASE_HEAD, "scope": SCOPE,
            "matched_input_sha256": {name: variant.sha256(data) for name, data in matched.items()},
            "matched_non_source_provenance_sha256": variant.sha256("\n".join(reference_provenance).encode()),
            "measurements": measurements}


def markdown(report):
    measurements = report["measurements"]
    lines = ["## GNSS code-generation controls", "",
             f"Matched build inputs and ABI checks; base `{BASE_HEAD}` with validated source overlays.", "",
             "All sizes are bytes. Parentheses show the change relative to `current`.", ""]

    def table(title, rows):
        lines.extend([title, "", "| Measurement | current | outlined (Δ) | borrowed (Δ) | combined (Δ) |",
                      "| --- | ---: | ---: | ---: | ---: |"])
        for label, values in rows:
            first, *others = values
            cells = [f"{first:,}"] + [f"{value:,} ({value - first:+,})" for value in others]
            lines.append("| " + " | ".join([label, *cells]) + " |")
        lines.append("")

    table("### Final image", [(label, [measurements[case]["metrics"][key] for case in CASES])
                               for key, label in METRICS.items()])
    sizes = {case: {s["name"]: s["size"] for s in measured["allocated_sections"]}
             for case, measured in measurements.items()}
    rows = []
    for name in sorted(set().union(*(set(values) for values in sizes.values()))):
        values = [sizes[case].get(name, 0) for case in CASES]
        if len(set(values)) > 1:
            rows.append((f"`{name}`", values))
    if rows:
        table("### Changed allocated sections", rows)
        lines.extend(["Allocated-section rows include NOBITS and linker padding/aliases; "
                      "the image metrics use the repository's accounting exclusions.", ""])
    else:
        lines.extend(["No allocated section sizes changed.", ""])
    table("### Whole-function definitions", [(f"`{key}`", [measurements[case]["symbols"][key]["emitted_bytes"]
                                                          for case in CASES]) for key in SYMBOLS])
    lines.extend(["Zero means no separate named definition, not absent behavior. Defined aliases sharing "
                  "one address and size are counted once within each row. Outlined definitions were "
                  "required and found in both outlined controls.", "", SCOPE, ""])
    return "\n".join(lines)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("evidence_root", type=Path)
    args = parser.parse_args()
    root = args.evidence_root.resolve()
    if not root.is_dir():
        parser.error("evidence_root must be an existing directory")
    try:
        report = compare(root)
    except (OSError, ValueError, KeyError, TypeError) as error:
        # Replace an earlier successful report, so a failed recheck cannot leave
        # stale measurements looking current in the retained evidence directory.
        report = {"schema_version": 1, "status": "error", "base_head": BASE_HEAD, "error": str(error)}
        (root / "comparison.json").write_text(json.dumps(report, indent=2) + "\n")
        print(f"comparison refused: {error}", file=sys.stderr)
        return 1
    (root / "comparison.json").write_text(json.dumps(report, indent=2) + "\n")
    print(markdown(report), end="")
    return 0


if __name__ == "__main__":
    sys.exit(main())
