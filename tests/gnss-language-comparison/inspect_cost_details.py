#!/usr/bin/env python3
"""Read-only supplementary map, frame, and interaction observations.

Consumes cost_attribution.py's verified accounting. Does not run target firmware.
"""

import argparse
import collections
import hashlib
import json
from pathlib import Path
import re


def digest(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()


def check(condition, message):
    if not condition:
        raise ValueError(message)


def rodata_entries(path, expected):
    text = path.read_text()
    start = re.search(r"^\.flash\.rodata\s+0x[0-9a-f]+\s+(0x[0-9a-f]+).*$", text, re.M)
    check(start is not None, f"Missing rodata output section: {path}")
    chunk = text[start.end():]
    stop = re.search(r"^\S", chunk, re.M)
    if stop:
        chunk = chunk[:stop.start()]
    rows, pending = [], None
    for line in chunk.splitlines():
        section = re.match(r"^ (\.[^\s]+|\*fill\*)\s*(.*)$", line)
        if section:
            pending, tail = section.groups()
        else:
            tail = line.lstrip()
        if pending:
            entry = re.match(r"(0x[0-9a-f]+)\s+(0x[0-9a-f]+)(?:\s|$)(.*)", tail)
            if entry:
                rows.append({"input_section": pending, "address": int(entry[1], 16),
                             "size": int(entry[2], 16), "owner": entry[3].strip()})
                pending = None
    check(sum(row["size"] for row in rows) == int(start[1], 16) == expected,
          f"RoData map sum mismatch: {path}")
    return rows


def select_unicode_tables(nm_path, entries):
    rows = []
    for line in nm_path.read_text().splitlines():
        match = re.match(r"^([0-9a-f]+)\s+([0-9a-f]+)\s+\S\s+(core::unicode::.+)$", line)
        if not match:
            continue
        address, size = int(match[1], 16), int(match[2], 16)
        matching = [row for row in entries if row["address"] == address and row["size"] == size]
        if matching:
            check(len(matching) == 1, "Ambiguous Unicode table map entry")
            rows.append({"name": match[3], **matching[0]})
    check(len({(row["address"], row["size"]) for row in rows}) == len(rows),
          "Duplicate Unicode table ranges")
    return rows


def frames(path):
    text = path.read_text()
    headers = list(re.finditer(r"(?m)^([0-9a-f]+) <(.+)>:\n", text))
    rows = []
    for index, header in enumerate(headers):
        address, name = header.groups()
        if not (name == "aiding_run" or "pipeline" in name and
                ("State>::inject" in name or "State>::download" in name or
                 name.endswith(("load_cache", "save_cache")))):
            continue
        body = text[header.end():headers[index + 1].start() if index + 1 < len(headers) else len(text)]
        first = body.splitlines()[0]
        entry = re.search(r"\bentry\s+a1,\s*(0x[0-9a-f]+|[0-9]+)", first)
        check(entry is not None, f"Missing fixed windowed frame: {path}/{name}")
        rows.append({"name": name, "address": int(address, 16), "entry_instruction": first.strip(),
                     "fixed_frame_bytes": int(entry[1], 0),
                     "memcpy_target_loads": [line.strip() for line in body.splitlines() if "<memcpy>" in line]})
    return rows


def subtract(after, before):
    return {key: after.get(key, 0) - before.get(key, 0) for key in sorted(after.keys() | before.keys())}


def main():
    args = argparse.ArgumentParser(description=__doc__)
    args.add_argument("--accounting", type=Path, required=True, help="Output from cost_attribution.py")
    args.add_argument("--out", type=Path, required=True, help="JSON output outside evidence and measured sources")
    options = args.parse_args()
    accounting_path, output = options.accounting.resolve(), options.out.resolve()
    check(output != accounting_path, "Output must not overwrite accounting input")
    check(not output.is_relative_to(Path(__file__).resolve().parent), "Output must be outside measured sources")
    accounting = json.loads(accounting_path.read_text())
    evidence = Path(accounting["identity"]["evidence_directory"]).resolve()
    check(not output.is_relative_to(evidence), "Output must be outside evidence")
    report_path = evidence / "cost-comparison.json"
    check(digest(report_path) == accounting["identity"]["report_sha256"], "Report changed")
    report = json.loads(report_path.read_text())
    pairs = {(p["after"], p["before"]): p for p in accounting["pairs"]}
    result = {"calculation_sha256": digest(Path(__file__)),
              "accounting_sha256": digest(accounting_path),
              "evidence_identity": accounting["identity"],
              "limits": "Map contributions use final post-relaxation sizes. Merged strings may be charged to one input section regardless of their source. Fixed function frames are not whole-call-chain peaks; runtime stack marks are observations from the retained emulator corpus, not hardware bounds. Named functions/tables identify retained bytes, not uniquely attributable language costs.",
              "cases": {}, "interactions": {}}
    for case, values in accounting["cases"].items():
        directory = evidence / case
        manifest = json.loads((directory / "artifacts.json").read_text())
        for name in ("firmware.map", "symbols-demangled.txt", "disassembly.txt"):
            check(digest(directory / name) == manifest[name], f"Changed artifact: {case}/{name}")
        entries = rodata_entries(directory / "firmware.map", values["ledger"]["flash_rodata"])
        tables = select_unicode_tables(directory / "symbols-demangled.txt", entries)
        observed = report["cases"][case]["behavior"]["cases"]
        result["cases"][case] = {
            "disassembly_sha256": digest(directory / "disassembly.txt"),
            "rodata_entries": entries, "unicode_tables": tables,
            "unicode_table_bytes": sum(row["size"] for row in tables),
            "selected_frames": frames(directory / "disassembly.txt"),
            "observed_stack_max": max(row["stack_used"] for row in observed),
            "observed_heap_peak_max": max(row["heap_peak"] for row in observed),
        }

    def interaction(name, terms):
        total = collections.Counter()
        for coefficient, after, before in terms:
            for component, value in pairs[after, before]["ledger"].items():
                total[component] += coefficient * value
        check(sum(v for k, v in total.items() if k != "allocated_flash_payload") == total["allocated_flash_payload"],
              f"Interaction does not reconcile: {name}")
        result["interactions"][name] = {
            "terms": [{"coefficient": c, "after": a, "before": b} for c, a, b in terms],
            "ledger": dict(sorted(total.items())),
        }

    interaction("nativefs_source_change_lean_minus_diagnostic", [
        (1, "rust-lean-nativefs", "rust-lean-full"), (-1, "rust-full-nativefs", "rust-full")])
    interaction("std_combined_source_change_lean_minus_diagnostic", [
        (1, "rust-lean-std-combined", "rust-lean-full"), (-1, "rust-full-std-combined", "rust-full")])
    interaction("structure_source_change_lean_minus_diagnostic", [
        (1, "rust-lean-structure", "rust-lean-full"), (-1, "rust-full-structure", "rust-full")])
    interaction("structure_minus_independent_borrow_and_outline", [
        (1, "rust-full-structure", "rust-full"), (-1, "rust-full-borrow", "rust-full"),
        (-1, "rust-full-outline", "rust-full")])
    interaction("std_combined_minus_independent_structure_and_stdloops", [
        (1, "rust-full-std-combined", "rust-full"), (-1, "rust-full-structure", "rust-full"),
        (-1, "rust-full-stdloops", "rust-full")])
    interaction("native_combined_minus_independent_structure_and_nativefs", [
        (1, "rust-full-native-combined", "rust-full"), (-1, "rust-full-structure", "rust-full"),
        (-1, "rust-full-nativefs", "rust-full")])
    interaction("original_pipeline_increment_lean_minus_diagnostic", [
        (1, "rust-lean-full", "rust-lean-base"), (-1, "rust-full", "rust-base")])
    interaction("nativefs_pipeline_increment_lean_minus_diagnostic", [
        (1, "rust-lean-nativefs", "rust-lean-base"), (-1, "rust-full-nativefs", "rust-base")])
    output.parent.mkdir(parents=True, exist_ok=True)
    output.write_text(json.dumps(result, indent=2) + "\n")
    print(json.dumps({"output": str(output), "interactions": result["interactions"]}, indent=2))


if __name__ == "__main__":
    main()
