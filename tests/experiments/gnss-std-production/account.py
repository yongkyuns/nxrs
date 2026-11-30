#!/usr/bin/env python3
"""Reconcile final production ELF/map bytes using the existing retained parser.

Read-only with respect to evidence. Function names describe where emitted bytes
reside; inlining prevents them from isolating application or language costs.
"""

import argparse
import collections
import hashlib
import importlib.util
import json
from pathlib import Path
import sys


def require(condition, message):
    if not condition:
        raise ValueError(message)


def digest(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()


def analyze(parser, directory):
    allocated, functions = parser.elf_functions(
        directory / "nuttx/nuttx", directory / "symbols-demangled.txt")
    mapped = parser.map_text_accounting(directory / "nuttx/nuttx.map")
    bodies = sum(row["size"] for row in functions if row["section"] == ".flash.text")
    require(sum(mapped.values()) == allocated[".flash.text"], "Map/ELF section mismatch")
    require(mapped.get("text", 0) >= bodies, "Functions exceed text inputs")
    require(mapped.get("other", 0) == 0, "Unclassified flash text input")
    ledger = {
        "flash_function_bodies": bodies,
        "flash_text_outside_function_ranges": mapped.get("text", 0) - bodies,
        "flash_literals": mapped.get("literals", 0),
        "flash_text_padding": mapped.get("padding", 0),
        "flash_rodata": allocated[".flash.rodata"],
        "other_allocated_progbits": sum(value for name, value in allocated.items()
                                        if name not in (".flash.text", ".flash.rodata")),
    }
    require(sum(ledger.values()) == sum(allocated.values()), "Ledger does not reconcile")
    return {
        "linked_flash": sum(allocated.values()),
        "ledger": ledger,
        "allocated_progbits": allocated,
        "source": (directory / "source.txt").read_text(),
        "inputs_sha256": {name: digest(directory / name) for name in (
            "nuttx/nuttx", "nuttx/nuttx.map", "symbols-demangled.txt", "source.txt")},
    }, functions


def named_changes(before, after):
    indexed = []
    for functions in (before, after):
        names = collections.defaultdict(list)
        for row in functions:
            names[row["identity"]].append(row)
        indexed.append(names)
    changes = []
    for name in sorted(indexed[0].keys() | indexed[1].keys()):
        ranges = [index.get(name, []) for index in indexed]
        totals = []
        for rows in ranges:
            total = collections.Counter()
            for row in rows:
                total[row["section"]] += row["size"]
            totals.append(total)
        delta = {section: totals[1][section] - totals[0][section]
                 for section in totals[0].keys() | totals[1].keys()
                 if totals[1][section] != totals[0][section]}
        if delta:
            changes.append({
                "name": name, "before": sum(totals[0].values()),
                "after": sum(totals[1].values()), "delta": sum(delta.values()),
                "delta_by_section": delta, "before_ranges": ranges[0], "after_ranges": ranges[1],
            })
    return sorted(changes, key=lambda row: (-abs(row["delta"]), row["name"]))


def main():
    arguments = argparse.ArgumentParser(description=__doc__)
    arguments.add_argument("--evidence", type=Path, required=True)
    arguments.add_argument("--parser", type=Path, required=True,
                           help="Existing tests/gnss-language-comparison/attribution.py")
    arguments.add_argument("--out", type=Path, required=True)
    args = arguments.parse_args()
    evidence, output, parser_path = args.evidence.resolve(), args.out.resolve(), args.parser.resolve()
    require(not output.is_relative_to(evidence), "Write calculation outside retained evidence")
    sys.dont_write_bytecode = True
    spec = importlib.util.spec_from_file_location("retained_attribution", parser_path)
    parser = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(parser)
    cases, functions = {}, {}
    for case in ("baseline", "candidate"):
        cases[case], functions[case] = analyze(parser, evidence / case)
    delta = parser.subtract(cases["candidate"]["ledger"], cases["baseline"]["ledger"])
    total = cases["candidate"]["linked_flash"] - cases["baseline"]["linked_flash"]
    require(sum(delta.values()) == total, "Pair ledger does not reconcile")
    changes = named_changes(functions["baseline"], functions["candidate"])
    require(sum(row["delta_by_section"].get(".flash.text", 0) for row in changes)
            == delta["flash_function_bodies"], "Named flash bodies do not reconcile")
    report = {
        "schema_version": 1,
        "scope": "Read-only final ELF/map accounting; named bytes include inlined library code and are not causal Rust/std overhead.",
        "calculation_sha256": digest(Path(__file__)),
        "parser_sha256": digest(parser_path),
        "cases": cases, "linked_flash_delta": total, "ledger_delta": delta,
        "changed_function_identities": changes,
    }
    output.parent.mkdir(parents=True, exist_ok=True)
    output.write_text(json.dumps(report, indent=2) + "\n")
    print(json.dumps({"output": str(output), "linked_flash_delta": total,
                      "ledger_delta": delta, "largest_function_changes": [
                          {key: row[key] for key in ("name", "before", "after", "delta")}
                          for row in changes[:15]]}, indent=2))


if __name__ == "__main__":
    main()
