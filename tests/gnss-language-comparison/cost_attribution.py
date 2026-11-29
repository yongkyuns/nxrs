#!/usr/bin/env python3
"""Read-only ELF/map accounting for a retained GNSS cost-comparison artifact.

Uses the retained attribution.py parser and grouping rules. Does not build, run
firmware, or substitute for the cost report's separate runtime qualification.
Outputs are written outside the evidence and measured source directories.
"""

import argparse
import ast
import collections
import hashlib
import importlib.util
import json
from pathlib import Path
import sys


SOURCE = Path("tests/gnss-language-comparison")


def check(condition, message):
    if not condition:
        raise ValueError(message)


def digest(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()


def load(path):
    return json.loads(path.read_text())


def retained_source(evidence, identity, name):
    relative = SOURCE / name
    path = evidence / "source" / relative
    check(digest(path) == identity["files"][relative.as_posix()],
          f"Retained calculation source changed: {relative}")
    return path


def literal_assignment(path, name):
    values = [node.value for node in ast.parse(path.read_text()).body
              if isinstance(node, ast.Assign)
              and any(isinstance(t, ast.Name) and t.id == name for t in node.targets)]
    check(len(values) == 1, f"Expected one literal assignment for {name}: {path}")
    return ast.literal_eval(values[0])


def parser_module(path):
    # Importing this accounting module must not create __pycache__ in evidence.
    sys.dont_write_bytecode = True
    spec = importlib.util.spec_from_file_location("retained_gnss_attribution", path)
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


def named_delta(parser, before_rows, after_rows, language):
    indexed = []
    for functions in (before_rows, after_rows):
        names = collections.defaultdict(list)
        for row in functions:
            names[row["identity"]].append(row)
        indexed.append(names)
    rows, groups, flash_groups = [], collections.Counter(), collections.Counter()
    for name in sorted(indexed[0].keys() | indexed[1].keys()):
        before, after = indexed[0].get(name, []), indexed[1].get(name, [])
        sections = []
        for ranges in (before, after):
            totals = collections.Counter()
            for row in ranges:
                totals[row["section"]] += row["size"]
            sections.append(totals)
        delta_by_section = {k: v for k, v in parser.subtract(sections[1], sections[0]).items() if v}
        old, new = sum(sections[0].values()), sum(sections[1].values())
        if old != new or delta_by_section:
            group = parser.body_group(name, language)
            groups[group] += new - old
            flash_groups[group] += delta_by_section.get(".flash.text", 0)
            rows.append({"name": name, "before": old, "after": new, "delta": new - old,
                         "delta_by_section": delta_by_section, "group": group,
                         "before_ranges": before, "after_ranges": after})
    return {"body_groups": dict(sorted(groups.items())),
            "flash_text_body_groups": dict(sorted(flash_groups.items())),
            "named_body_deltas": sorted(rows, key=lambda row: (-row["delta"], row["name"]))}


def requested_pairs(report, lean_reference):
    variants, policies = report["variants"], report["diagnostic_policy_controls"]
    core = {"c-base", "c-full", "rust-base", "rust-full"}
    check(set(report["cases"]) == core | variants.keys() | policies.keys(),
          "Report contains an unclassified case")
    check(set(lean_reference) == set(policies), "Lean reference mapping differs from report policies")
    pairs = []

    def add(after, before, kind):
        check(after in report["cases"] and before in report["cases"],
              f"Missing comparison case: {after} minus {before}")
        check((after, before) not in [(a, b) for a, b, _ in pairs], "Duplicate comparison")
        pairs.append((after, before, kind))

    add("c-full", "c-base", "pipeline_increment")
    add("rust-full", "rust-base", "pipeline_increment")
    add("rust-base", "c-base", "fixed_baseline_gap")
    add("rust-lean-base", "c-base", "fixed_baseline_gap")
    for case, record in {**variants, **policies}.items():
        if case != record["baseline"]:
            add(case, record["baseline"], "pipeline_increment")
    for case in variants:
        add(case, "rust-full", "equivalent_source_change")
    for case, reference in lean_reference.items():
        add(case, reference, "panic_diagnostic_policy_change")
    for case in ("rust-lean-nativefs", "rust-lean-structure", "rust-lean-std-combined"):
        add(case, "rust-lean-full", "source_change_under_lean_policy")
    return pairs


def summarize(result):
    lines = ["# GNSS cost attribution", "", result["method"]["limits"], "",
             "All amounts are bytes. Every case ledger reconciles with its reported linked flash; "
             "every analyzed ELF, map and symbol file matches its artifact manifest.", "",
             "| Image | Linked flash | Named flash bodies | Literals | Read-only data |",
             "| --- | ---: | ---: | ---: | ---: |"]
    for case, values in result["cases"].items():
        ledger = values["ledger"]
        lines.append("| " + case + " | " + " | ".join(f"{ledger[k]:,}" for k in
                     ("allocated_flash_payload", "flash_text_function_bodies", "flash_text_literals", "flash_rodata")) + " |")
    lines += ["", "## Pairwise ledger", "",
              "Each row is after minus before. The six component deltas sum to the total.", "",
              "| After − before | Total | Flash bodies | Outside ranges | Literals | Padding | Read-only data | Other allocated |",
              "| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |"]
    for pair in result["pairs"]:
        ledger = pair["ledger"]
        lines.append("| " + pair["after"] + " − " + pair["before"] + " | " + " | ".join(
            f"{ledger[k]:+,}" for k in ("allocated_flash_payload", "flash_text_function_bodies",
            "flash_text_outside_function_ranges", "flash_text_literals", "flash_text_padding",
            "flash_rodata", "other_allocated_progbits")) + " |")
    lines += ["", "## Largest named-body changes per pair", "",
              "The JSON contains every changed identity and its exact ELF ranges. Below are up to 12 "
              "identities per pair, ordered by absolute size change. Sizes include all executable sections; "
              "the JSON also records the section deltas. Names cannot reveal costs inlined into a caller."]
    for pair in result["pairs"]:
        lines += ["", "### " + pair["after"] + " − " + pair["before"], "",
                  "| Function identity | Before | After | Change | Group |",
                  "| --- | ---: | ---: | ---: | --- |"]
        ordered = sorted(pair["named_body_deltas"], key=lambda row: (-abs(row["delta"]), row["name"]))
        for row in ordered[:12]:
            name = row["name"].replace("|", "\\|").replace("`", "'")
            lines.append(f"| `{name}` | {row['before']:,} | {row['after']:,} | {row['delta']:+,} | {row['group']} |")
    lines += ["", "## Evidence and calculation identity", "",
              "```json", json.dumps(result["identity"], indent=2), "```", ""]
    return "\n".join(lines)


def main():
    args = argparse.ArgumentParser(description=__doc__)
    args.add_argument("--evidence", type=Path, required=True, help="Directory containing cost-comparison.json")
    args.add_argument("--out", type=Path, required=True, help="JSON output outside evidence and measured sources")
    options = args.parse_args()
    evidence, output = options.evidence.resolve(), options.out.resolve()
    markdown = output.with_suffix(".md").resolve()
    check(output != markdown, "Use a JSON output filename")
    for destination in (output, markdown):
        check(not destination.is_relative_to(evidence), "Output must be outside retained evidence")
        check(not destination.is_relative_to(Path(__file__).resolve().parent),
              "Output must be outside measured sources")
    report_path, inputs_path = evidence / "cost-comparison.json", evidence / "inputs.json"
    report, identity = load(report_path), load(inputs_path)
    check(report["status"] == "matched", "Cost report has not qualified all cases")
    check(report["source"] == identity["source"], "Report and inputs identify different source")
    parser_path = retained_source(evidence, identity, "attribution.py")
    cost_path = retained_source(evidence, identity, "cost.py")
    parser = parser_module(parser_path)
    references = literal_assignment(cost_path, "LEAN_REFERENCE")
    result = {
        "schema_version": 1,
        "identity": {"evidence_directory": str(evidence), "source": report["source"],
                     "report_sha256": digest(report_path), "inputs_sha256": digest(inputs_path),
                     "calculation": str(Path(__file__).resolve()), "calculation_sha256": digest(Path(__file__)),
                     "reused_parser": str(parser_path), "reused_parser_sha256": digest(parser_path),
                     "reference_mapping_source": str(cost_path), "reference_mapping_source_sha256": digest(cost_path),
                     "toolchains_sha256": digest(evidence / "toolchains.json"),
                     "runtime_sha256": digest(evidence / "runtime.json")},
        "method": {
            "qualification": "Read-only accounting. Runtime and source-equivalence qualification come from cost-comparison.json; this script does not replay firmware.",
            "payload": "Sum of nonempty allocated PROGBITS sections, reconciled with each report linked_flash metric; this is not the padded firmware file size.",
            "ranges": "Reuse retained attribution.py: deduplicate exact ELF STT_FUNC aliases; reject overlapping ranges; reconcile final link-map text, literals and padding with ELF .flash.text.",
            "identity": "Reuse retained normalization of aiding_rust_base/full; sum distinct ranges with one normalized demangled identity before subtraction.",
            "named_deltas": "All executable-section function bodies. Per-section deltas and flash-only group totals are also retained; text outside named ranges remains explicit.",
            "limits": "Named groups describe where linked bytes reside, not causal language overhead. Application bodies include inlined library code, checks and compiler decisions. Toolchains and APIs differ. Lean policy comparisons change panic diagnostics and are not equivalent source optimizations.",
            "group_rules_in_order": parser.GROUP_DEFINITIONS,
            "lean_reference": references,
        }, "cases": {}, "pairs": [],
    }
    all_ranges = {}
    for case, reported in report["cases"].items():
        check(Path(case).name == case and case not in (".", ".."), "Invalid case directory")
        directory = evidence / case
        values, all_ranges[case] = parser.analyze_case(directory)
        manifest_path = directory / "artifacts.json"
        manifest = load(manifest_path)
        for name, value in values["inputs_sha256"].items():
            check(value == manifest[name], f"Changed artifact: {case}/{name}")
        check(values["ledger"]["allocated_flash_payload"] == reported["metrics"]["linked_flash"],
              f"Ledger disagrees with reported linked flash: {case}")
        values["artifact_manifest_sha256"] = digest(manifest_path)
        values["reported_metrics"] = reported["metrics"]
        result["cases"][case] = values
    for after, before, kind in requested_pairs(report, references):
        pair = {"after": after, "before": before, "kind": kind,
                "ledger": parser.subtract(result["cases"][after]["ledger"], result["cases"][before]["ledger"])}
        pair.update(named_delta(parser, all_ranges[before], all_ranges[after], "c" if after.startswith("c-") else "rust"))
        body_delta = result["cases"][after]["all_function_body_bytes"] - result["cases"][before]["all_function_body_bytes"]
        pair["all_function_body_bytes"] = body_delta
        check(sum(row["delta"] for row in pair["named_body_deltas"]) == body_delta, "Named body delta mismatch")
        check(sum(pair["body_groups"].values()) == body_delta, "Body group delta mismatch")
        check(sum(pair["flash_text_body_groups"].values()) == pair["ledger"]["flash_text_function_bodies"],
              "Flash body group delta mismatch")
        check(sum(v for k, v in pair["ledger"].items() if k != "allocated_flash_payload") == pair["ledger"]["allocated_flash_payload"],
              "Pair ledger components do not sum")
        result["pairs"].append(pair)
    output.parent.mkdir(parents=True, exist_ok=True)
    markdown.parent.mkdir(parents=True, exist_ok=True)
    output.write_text(json.dumps(result, indent=2) + "\n")
    markdown.write_text(summarize(result))
    print(json.dumps({"output": str(output), "summary": str(markdown), "verified_cases": len(result["cases"]),
                      "comparisons": [{"after": p["after"], "before": p["before"], "kind": p["kind"],
                                       "linked_flash_delta": p["ledger"]["allocated_flash_payload"]} for p in result["pairs"]]}, indent=2))


if __name__ == "__main__":
    main()
