#!/usr/bin/env python3
"""Validate retained images and compare total and incremental firmware costs."""
import argparse
import hashlib
import json
from pathlib import Path
import re
import sys

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[1]
sys.path.insert(0, str(ROOT / "tests"))
from rtos_harness.images import esp_idf_section_accounting, parse_sections

CASES = ("c-base", "c-full", "rust-base", "rust-full")
METRICS = ("linked_flash", "static_ram", "unpadded_image")
NM = re.compile(r"^\s*([0-9a-fA-F]+)\s+([0-9a-fA-F]+)\s+([A-Za-z])\s+(.+)$")


def digest(path):
    return hashlib.sha256(Path(path).read_bytes()).hexdigest()


def load(path):
    return json.loads(path.read_text())


def config_identity(path):
    # Same explicit exclusions as the established native C builder. No library,
    # timing, heap, scheduler, security or observation option is normalized away.
    excluded = {"CONFIG_EXAMPLES_NXRS_STD_APP", "CONFIG_EXAMPLES_NXRS_BENCH"}
    result = []
    for line in path.read_text().splitlines():
        if not line.startswith("CONFIG_") or line.split("=", 1)[0] in excluded:
            continue
        if line.startswith("CONFIG_BASE_DEFCONFIG=") and line.endswith('-dirty"'):
            line = line.removesuffix('-dirty"') + '"'
        result.append(line)
    return "\n".join(sorted(result)) + "\n"


def largest_functions(path):
    bodies = {}
    for line in path.read_text().splitlines():
        match = NM.match(line)
        if not match or match[3] not in "tTwW":
            continue
        address, size = int(match[1], 16), int(match[2], 16)
        if size:
            bodies.setdefault((address, size), []).append(match[4])
    return [{"address": hex(address), "bytes": size, "names": names}
            for (address, size), names in sorted(bodies.items(), key=lambda item: -item[0][1])[:30]]


def compare(root):
    identity = load(root / "inputs.json")
    for relative, expected in identity["files"].items():
        path = root / "source" / relative
        if digest(path) != expected:
            raise ValueError("retained experiment source changed: " + relative)
    runtime = load(root / "runtime.json")
    if runtime.get("runtime") != "qemu-functional" or set(runtime.get("images", {})) != set(CASES):
        raise ValueError("four completed target runtime controls required")
    cases = {}
    normalized = None
    common_native = None
    for case in CASES:
        directory = root / case
        for name, expected in load(directory / "artifacts.json").items():
            if Path(name).name != name or digest(directory / name) != expected:
                raise ValueError("changed artifact: " + case + "/" + name)
        config = config_identity(directory / "resolved.config")
        if normalized is not None and config != normalized:
            raise ValueError("unmatched native configuration: " + case)
        normalized = config
        helpers = load(directory / "common-native.json")
        if common_native is not None and helpers != common_native:
            raise ValueError("common C runner/observer emitted code differs: " + case)
        common_native = helpers
        text = (directory / "sections.txt").read_text()
        if "Tensilica Xtensa" not in text or not re.search(r"Type:\s+EXEC\b", text):
            raise ValueError("expected final linked Xtensa executable")
        sections = parse_sections(text)
        counts = esp_idf_section_accounting(sections)
        symbols = (directory / "symbols-demangled.txt").read_text()
        for name in ("aidingbench_main", "aiding_run", "aiding_layout", "bench_main"):
            if not re.search(r"(?m)^\s*[0-9a-f]+\s+[0-9a-f]+\s+[TtWw]\s+" + name + r"$", symbols):
                raise ValueError("required entry is missing: " + case + "/" + name)
        if case.startswith("c-") and re.search(r"(?:core|alloc|std)::|(?:^|\s)(?:__rust_|__rdl_|_RN)", symbols):
            raise ValueError("native control retained Rust code")
        if case.startswith("rust-"):
            if load(directory / "frontend/abi-report.json").get("errors") != []:
                raise ValueError("target ABI checks failed")
            if load(directory / "windowed-stack.json").get("status") != "passed":
                raise ValueError("Rust windowed-stack guard failed")
        observation = runtime["images"][case]
        if observation["image_sha256"] != digest(directory / "firmware.merged.bin") or observation["behavior_sha256"] != digest(directory / "behavior.json"):
            raise ValueError("runtime does not identify retained image/report")
        console = directory / "runtime" / ("console-0-" + case + ".log")
        if observation["console_sha256"] != digest(console):
            raise ValueError("runtime transcript changed")
        import oracle
        parsed = oracle.verify(console.read_text(), baseline=case.endswith("base"))
        if parsed != load(directory / "behavior.json"):
            raise ValueError("independent oracle replay differs")
        cases[case] = {
            "metrics": {"linked_flash": counts["loadbearing_flash_bytes"],
                        "static_ram": counts["resident_ram_bytes"],
                        "unpadded_image": (directory / "firmware.bin").stat().st_size},
            "allocated_sections": {s["name"]: s["size"] for s in sections if "A" in s["flags"]},
            "largest_emitted_functions": largest_functions(directory / "symbols-demangled.txt"),
            "behavior": parsed,
        }
    resource_fields = {"state_bytes", "heap_before", "heap_after", "heap_peak",
                       "stack_used", "stack_usable", "elapsed_us"}
    logical = lambda case: [{key: value for key, value in row.items() if key not in resource_fields}
                            for row in cases[case]["behavior"]["cases"]]
    if logical("c-full") != logical("rust-full"):
        raise ValueError("full C/Rust outcomes, logical counters, timestamps or output hashes differ")
    def delta(a, b):
        return {key: cases[a]["metrics"][key] - cases[b]["metrics"][key] for key in METRICS}
    c = delta("c-full", "c-base")
    rust = delta("rust-full", "rust-base")
    return {
        "status": "matched", "source": identity["source"],
        "scope": "isolated aiding transaction, supported Rust/LLVM vs C/GCC; emulator functional/resource evidence, not physical latency or a universal language overhead",
        "config_sha256": hashlib.sha256(normalized.encode()).hexdigest(),
        "common_native_sha256": hashlib.sha256(json.dumps(common_native, sort_keys=True).encode()).hexdigest(),
        "full_logical_behavior": "identical outcomes, counters, timestamps and output hashes for every corpus case",
        "cases": cases, "fixed_rust_minus_c": delta("rust-base", "c-base"),
        "full_rust_minus_c": delta("rust-full", "c-full"),
        "c_pipeline_increment": c, "rust_pipeline_increment": rust,
        "incremental_rust_minus_c": {key: rust[key] - c[key] for key in METRICS},
    }


def markdown(report):
    lines = ["# Isolated GNSS aiding: Rust and C", "", report["scope"], "",
             "All size values are bytes. Complete linked images include the common fixture runner; emitted native helper code and relocations match across all four controls.", "",
             "| Image | Linked flash | Static RAM | Unpadded image |",
             "| --- | ---: | ---: | ---: |"]
    for case in CASES:
        values = report["cases"][case]["metrics"]
        lines.append("| " + case + " | " + " | ".join(f"{values[k]:,}" for k in METRICS) + " |")
    lines += ["", "| Comparison | Linked flash | Static RAM | Unpadded image |",
              "| --- | ---: | ---: | ---: |"]
    labels = {"c_pipeline_increment": "C pipeline − C baseline",
              "rust_pipeline_increment": "Rust pipeline − Rust baseline",
              "fixed_rust_minus_c": "Rust baseline − C baseline",
              "full_rust_minus_c": "Rust full − C full",
              "incremental_rust_minus_c": "Rust pipeline increment − C pipeline increment"}
    for key, label in labels.items():
        lines.append("| " + label + " | " + " | ".join(f"{report[key][k]:+,}" for k in METRICS) + " |")
    lines += ["", "## Allocated section attribution", "",
              "| Section | C baseline | C full | Rust baseline | Rust full |",
              "| --- | ---: | ---: | ---: | ---: |"]
    sections = set().union(*(report["cases"][c]["allocated_sections"] for c in CASES))
    for section in sorted(sections):
        values = [report["cases"][c]["allocated_sections"].get(section, 0) for c in CASES]
        if len(set(values)) > 1:
            lines.append("| `" + section + "` | " + " | ".join(f"{v:,}" for v in values) + " |")
    lines += ["", "Section rows include linker padding/aliases; totals use the repository's existing ESP image accounting.", "",
              "## Observed resources", "",
              "| Image | Transaction state | Payload peak | Observed stack | Usable stack | Sampled heap peak |",
              "| --- | ---: | ---: | ---: | ---: | ---: |"]
    for case in CASES:
        resource = report["cases"][case]["behavior"]["resource_summary"]
        values = [str(resource["max_state_bytes"]), str(resource["max_payload_bytes"]),
                  str(resource["max_stack_used"]), ", ".join(map(str, resource["stack_usable"])),
                  str(resource["max_observed_heap_bytes"])]
        lines.append("| " + case + " | " + " | ".join(values) + " |")
    lines += ["", "Stack watermarks are cumulative within each common runner task and include its call path. Sampled heap peaks are observations, not transient-allocation bounds. Instrumented guest elapsed times remain per-case evidence; they are not physical latency measurements.", "",
              "All four images passed the independent corpus oracle on the target. Exact ABI/layout, allocation counts, output hashes and all individual resource observations are retained in comparison.json and behavior.json.", "",
              "Baseline subtraction estimates this scoped pipeline's incremental library/code cost. Production has additional integrated paths, including TLS/provider acquisition, mailbox/session coordination and NAV/PPS processing. Some may already be shared with its baseline; this experiment does not attribute the entire production aiding increment.", ""]
    return "\n".join(lines)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--evidence", type=Path, required=True)
    args = parser.parse_args()
    root = args.evidence.resolve()
    try:
        report = compare(root)
        (root / "comparison.json").write_text(json.dumps(report, indent=2) + "\n")
        text = markdown(report)
        (root / "comparison.md").write_text(text)
        print(text)
    except Exception as error:
        (root / "comparison.json").write_text(json.dumps({"status": "failed", "error": str(error)}, indent=2) + "\n")
        raise


if __name__ == "__main__":
    main()
