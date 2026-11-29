#!/usr/bin/env python3
"""Qualify declared Rust cost controls using the existing GNSS experiment tools.

Declared pipeline and diagnostic-profile substitutions use their original paths.
Every substitution is retained and checked; all other inputs remain identical.
The lean panic policy is measured separately from equivalent source changes.
This file never changes the production application or its profile.
"""
import argparse
from contextlib import contextmanager
import copy
import difflib
import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import sys

import build as original
import oracle

HERE, ROOT = original.HERE, original.ROOT
VARIANTS = {
    "rust-full-borrow": ("variant-borrow.rs", None),
    "rust-full-outline": ("variant-outline.rs", None),
    "rust-full-structure": ("variant-structure.rs", None),
    "rust-full-stdloops": ("variant-stdloops.rs", None),
    "rust-full-std-combined": ("variant-std-combined.rs", None),
    "rust-full-nativefs": ("variant-nativefs.rs", "native-file.c"),
    "rust-full-native-combined": ("variant-native-combined.rs", "native-file.c"),
    "rust-lean-base": (None, None),
    "rust-lean-full": (None, None),
    "rust-lean-structure": ("variant-structure.rs", None),
    "rust-lean-std-combined": ("variant-std-combined.rs", None),
    "rust-lean-nativefs": ("variant-nativefs.rs", "native-file.c"),
}
CASES = (*original.CASES, *VARIANTS)
LEAN = tuple(case for case in VARIANTS if case.startswith("rust-lean-"))
EQUIVALENT = tuple(case for case in VARIANTS if case not in LEAN)
HOST_CASES = (*original.CASES, *EQUIVALENT)
LEAN_REFERENCE = {"rust-lean-base": "rust-base", "rust-lean-full": "rust-full",
                  "rust-lean-structure": "rust-full-structure",
                  "rust-lean-std-combined": "rust-full-std-combined",
                  "rust-lean-nativefs": "rust-full-nativefs"}
WORKFLOW = ".github/workflows/gnss-std-cost.yml"
RESOURCE_FIELDS = {"state_bytes", "heap_before", "heap_after", "heap_peak",
                   "stack_used", "stack_usable", "elapsed_us"}
digest, save, command = original.digest, original.save, original.command


def inputs():
    identity = original.inputs()
    identity["files"][WORKFLOW] = digest(ROOT / WORKFLOW)
    return identity


def check_inputs(expected):
    if inputs() != expected:
        raise ValueError("cost experiment source inputs changed unexpectedly")


def logical(behavior):
    return [{key: value for key, value in row.items() if key not in RESOURCE_FIELDS}
            for row in behavior["cases"]]


@contextmanager
def applied(case, directory, identity):
    """Retain the exact declared override and restore the original on all exits."""
    check_inputs(identity)
    overlay = overlay_plan(case, identity)
    expected = copy.deepcopy(identity)
    before = {item["destination"]: (ROOT / item["destination"]).read_bytes()
              for item in overlay["files"]}
    for item in overlay["files"]:
        relative = item["destination"]
        replacement = (ROOT / item["source"]).read_bytes()
        expected["files"][relative] = item["applied_sha256"]
        (directory / item["retained"]).write_bytes(replacement)
        (directory / item["patch"]).write_text("".join(difflib.unified_diff(
            before[relative].decode().splitlines(True), replacement.decode().splitlines(True),
            fromfile="a/" + relative, tofile="b/" + relative)))
    save(directory / "overlay.json", overlay)
    save(directory / "applied-inputs.json", expected)
    try:
        for item in overlay["files"]:
            (ROOT / item["destination"]).write_bytes((ROOT / item["source"]).read_bytes())
        check_inputs(expected)
        yield overlay
        check_inputs(expected)
    finally:
        for relative, data in before.items():
            (ROOT / relative).write_bytes(data)
        check_inputs(identity)


def overlay_plan(case, identity):
    source, native = VARIANTS[case]
    substitutions = []
    if source:
        substitutions.append(("tests/gnss-language-comparison/pipeline.rs", source,
                              "applied-pipeline.rs", "pipeline.patch"))
    if case in LEAN:
        substitutions.append(("tests/profiles/gnss-language-comparison.toml", "cost-lean-profile.toml",
                              "applied-profile.toml", "profile.patch"))
    files = []
    for destination, filename, retained, patch in substitutions:
        source_relative = "tests/gnss-language-comparison/" + filename
        files.append({"destination": destination, "source": source_relative,
                      "original_sha256": identity["files"][destination],
                      "applied_sha256": identity["files"][source_relative],
                      "retained": retained, "patch": patch})
    return {"files": files,
            "native_source": "tests/gnss-language-comparison/" + native if native else None,
            "bin": "aiding-rust-base" if case.endswith("base") else "aiding-rust-full",
            "panic_immediate_abort": int(case in LEAN),
            "scope": "different panic/diagnostic policy" if case in LEAN else "equivalent source control"}


def verify_lean_profile(source_root):
    before = (source_root / "tests/profiles/gnss-language-comparison.toml").read_bytes()
    after = (source_root / "tests/gnss-language-comparison/cost-lean-profile.toml").read_bytes()
    old, new = b"panic-immediate-abort = false", b"panic-immediate-abort = true"
    if before.count(old) != 1 or after != before.replace(old, new):
        raise ValueError("lean profile must change only panic-immediate-abort false to true")


def host_variant(case, out, identity):
    directory = out / case
    directory.mkdir()
    binary = directory / "app"
    with applied(case, directory, identity) as overlay:
        links = [out / "runner.o"]
        if overlay["native_source"]:
            native = directory / "native-file.o"
            command(["gcc", "-std=c11", "-D_POSIX_C_SOURCE=200809L", "-Os", "-fno-lto",
                     "-ffunction-sections", "-fdata-sections", "-Wall", "-Wextra", "-Werror",
                     "-c", ROOT / overlay["native_source"], "-o", native], directory / "native-build.log")
            links.append(native)
        argv = ["rustc", "--edition=2021", "--crate-name", "rust_full",
                "-Copt-level=s", "-Clto=fat", "-Ccodegen-units=1", "-Cpanic=abort", "-Cdebuginfo=0"]
        for link in links:
            argv += ["-C", "link-arg=" + str(link)]
        actual = command([*argv, HERE / "main.rs", "-o", binary], directory / "build.log")
        command([binary], directory / "console.log")
        behavior = oracle.verify((directory / "console.log").read_text())
        save(directory / "behavior.json", behavior)
        save(directory / "build.json", {"domain": "host-functional", "case": case,
             "command": actual, "source_overlay": overlay, "image_sha256": digest(binary),
             "console_sha256": digest(directory / "console.log")})


def target_environment():
    environment = os.environ.copy()
    environment["NXRS_TARGET_C_FLAGS"] = "-std=c11 -DTM_TEST_DURATION=1 -Os -fno-lto"
    environment["EXTRAFLAGS"] = "-fno-lto"
    for key in ("CFLAGS", "CXXFLAGS", "CPPFLAGS", "LDFLAGS", "RUSTFLAGS", "CARGO_ENCODED_RUSTFLAGS"):
        environment.pop(key, None)
    return environment


def target_variant(case, out, identity):
    directory = out / case
    directory.mkdir()
    work = ROOT / "target/gnss-language-work"
    with applied(case, directory, identity) as overlay:
        argv = ["cargo", "+1.100.0", "nxrs", "build", "--manifest-path", HERE / "Cargo.toml",
                "--bin", overlay["bin"], "--profile", original.PROFILE,
                "--command", "aidingbench", "--stack-size", "16384",
                "--target-c-source", HERE / "runner.c", "--target-c-source", original.OBSERVE]
        if overlay["native_source"]:
            argv += ["--target-c-source", ROOT / overlay["native_source"]]
        argv += ["--out", work, "--clean"]
        try:
            actual = command(argv, directory / "build.log", target_environment())
        finally:
            original.retain_frontend(directory, work)
        original.retain_target(directory, work, "rust", work / "nuttx/staging/libapps.a")
        version = subprocess.check_output([work / "toolchain/bin/rustc", "--version", "--verbose"], text=True)
        provenance = (work / "provenance.txt").read_text()
        tools = json.loads((out / "toolchains.json").read_text())
        if version != tools["target_rustc"] or version.strip() not in provenance:
            raise ValueError("variant did not use the reference target Rust compiler")
        for expected in ("size_optimized=1", "trace_only_backtrace=1",
                         "panic_immediate_abort=" + str(overlay["panic_immediate_abort"])):
            if expected not in provenance.splitlines():
                raise ValueError("variant changed the frozen release policy: " + expected)
        save(directory / "build.json", {"domain": "nuttx-target", "case": case,
             "command": actual, "source_overlay": overlay,
             "checkout_path": str(ROOT), "build_path": str(work)})
        save(directory / "artifacts.json", {p.name: digest(p) for p in directory.iterdir()
             if p.is_file() and p.name != "artifacts.json"})


def compiler_inventory(out):
    roots = [ROOT / "target/qemu-tools/rust-installed",
             ROOT / "target/gnss-language-work/toolchain",
             ROOT / "target/qemu-tools/gcc"]
    candidates = []
    for root in roots:
        if root.is_dir():
            for path in root.rglob("*"):
                candidate = re.fullmatch(r"(?:.*-)?(?:clang|llc)(?:-[0-9.]+)?", path.name)
                if candidate and path.is_file() and os.access(path, os.X_OK):
                    candidates.append(str(path))
    save(out / "compiler-inventory.json", {
        "searched_installed_sdk_roots": list(map(str, roots)),
        "clang_or_llc_candidates": sorted(set(candidates)),
        "path_clang_not_qualified": shutil.which("clang"),
        "scope": "The selected qualified toolchains are Rust/LLVM and GCC. Presence alone does not qualify another frontend/backend."})


def build(kind, out):
    identity = inputs()
    verify_lean_profile(ROOT)
    # The original controls retain their original implementation and all gates.
    {"host": original.host, "target": original.target}[kind](out)
    check_inputs(identity)
    original.retain_inputs(out, identity)  # Also retain this workflow's identity.
    save(out / "cost-cases.json", {"controls": list(original.CASES), "equivalent_variants": list(EQUIVALENT),
         "diagnostic_policy_controls": list(LEAN), "declared_inputs": VARIANTS,
         "host_scope": "11 ordinary-behavior controls; lean policy is target-only and uses already host-tested pipeline sources",
         "scope": "all pipeline behavior remains in Rust; native helpers, where used, translate only OS primitives"})
    for case in EQUIVALENT if kind == "host" else VARIANTS:
        {"host": host_variant, "target": target_variant}[kind](case, out, identity)
    if kind == "host":
        reference = logical(json.loads((out / "c-full/behavior.json").read_text()))
        for case in ("rust-full", *EQUIVALENT):
            if logical(json.loads((out / case / "behavior.json").read_text())) != reference:
                raise ValueError("host logical behavior differs: " + case)
        save(out / "cost-equivalence.json", {"status": "passed", "cases": list(HOST_CASES),
             "scope": "ordinary behavior only; core panic-immediate-abort policy is not exercised by this host gate"})
    else:
        compiler_inventory(out)
    check_inputs(identity)
    print("PASS:", len(HOST_CASES if kind == "host" else CASES), kind, "controls retained", flush=True)


def execute(out):
    runner = original.module("gnss_cost_runtime", HERE / "run.py")
    runner.CASES = CASES
    saved = sys.argv
    try:
        sys.argv = [str(HERE / "run.py"), "--evidence", str(out)]
        runner.main()
    finally:
        sys.argv = saved


def report(out):
    reporter = original.module("gnss_cost_report", HERE / "report.py")
    reporter.CASES = ("c-base", "c-full", "rust-base", "rust-full", *VARIANTS)
    result = reporter.compare(out)
    identity = json.loads((out / "inputs.json").read_text())
    source_root = out / "source"
    verify_lean_profile(source_root)
    reference = logical(result["cases"]["c-full"]["behavior"])
    baseline_reference = logical(result["cases"]["c-base"]["behavior"])
    tools = json.loads((out / "toolchains.json").read_text())
    variants, policies = {}, {}
    for case in ("rust-base", "rust-full", *VARIANTS):
        provenance = (out / case / "frontend/provenance.txt").read_text()
        for expected in ("size_optimized=1", "trace_only_backtrace=1",
                         "panic_immediate_abort=" + str(int(case in LEAN))):
            if expected not in provenance.splitlines():
                raise ValueError("retained release policy differs: " + case + "/" + expected)
        if tools["target_rustc"].strip() not in provenance:
            raise ValueError("retained target Rust compiler differs: " + case)
    for case in VARIANTS:
        directory = out / case
        overlay = overlay_plan(case, identity)
        expected = copy.deepcopy(identity)
        for item in overlay["files"]:
            expected["files"][item["destination"]] = item["applied_sha256"]
            if digest(directory / item["retained"]) != item["applied_sha256"]:
                raise ValueError("retained source substitution changed: " + case)
            patch = "".join(difflib.unified_diff(
                (source_root / item["destination"]).read_text().splitlines(True),
                (source_root / item["source"]).read_text().splitlines(True),
                fromfile="a/" + item["destination"], tofile="b/" + item["destination"]))
            if (directory / item["patch"]).read_text() != patch:
                raise ValueError("retained overlay diff changed: " + case)
        build_record = json.loads((directory / "build.json").read_text())
        if (json.loads((directory / "applied-inputs.json").read_text()) != expected
                or json.loads((directory / "overlay.json").read_text()) != overlay
                or build_record.get("source_overlay") != overlay):
            raise ValueError("unverified source substitution: " + case)
        logical_reference = baseline_reference if case.endswith("base") else reference
        if logical(result["cases"][case]["behavior"]) != logical_reference:
            raise ValueError("target logical behavior differs: " + case)
        values = result["cases"][case]["metrics"]
        delta = lambda base: {key: values[key] - result["cases"][base]["metrics"][key]
                              for key in reporter.METRICS}
        baseline = "rust-lean-base" if case in LEAN else "rust-base"
        current = LEAN_REFERENCE[case] if case in LEAN else "rust-full"
        record = {"role": overlay["scope"], "baseline": baseline,
                  "pipeline_increment": delta(baseline),
                  "change_from_diagnostic_reference": delta(current)}
        if case.endswith("base"):
            record["fixed_rust_minus_c"] = delta("c-base")
        else:
            record["increment_over_c"] = {
                key: record["pipeline_increment"][key] - result["c_pipeline_increment"][key]
                for key in reporter.METRICS}
        (policies if case in LEAN else variants)[case] = record
    result["variants"] = variants
    result["diagnostic_policy_controls"] = policies
    result["full_logical_behavior"] = "all full variants have identical outcomes, counters, logical timestamps and output hashes"
    result["source_overlays"] = "verified declared pipeline/profile substitutions; all other inputs unchanged"
    result["panic_policy_scope"] = "lean controls change panic diagnostics; the normal-behavior corpus does not exercise Rust panic reporting"
    save(out / "cost-comparison.json", result)
    # The original formatter has four fixed section headers. Keep its original
    # four-control summary intact, then show source and policy controls apart.
    reporter.CASES = ("c-base", "c-full", "rust-base", "rust-full")
    summary = reporter.markdown(result).replace("comparison.json", "cost-comparison.json")
    lines = [summary, "## Equivalent Rust source controls", "",
             "The seven source controls keep the original diagnostic policy and workload. All values below are final linked-flash bytes.", "",
             "| Variant | Pipeline increment | Change from original Rust | Increment above C |",
             "| --- | ---: | ---: | ---: |"]
    for case, values in variants.items():
        lines.append(f"| {case} | {values['pipeline_increment']['linked_flash']:,} | "
                     f"{values['change_from_diagnostic_reference']['linked_flash']:+,} | {values['increment_over_c']['linked_flash']:+,} |")
    lean_base = policies["rust-lean-base"]
    lines += ["", "The native-filesystem cases are diagnostic controls using mechanical POSIX primitives. Their entire emitted native helper cost is included. They do not establish that a parallel production POSIX API is the appropriate NXRS design.", "",
              "## Separate immediate-abort policy controls", "",
              "Only panic-immediate-abort changes to true; trace-only, size, compiler, native configuration and workload remain fixed. Panic diagnostics differ, so these are separate policy choices rather than equivalent source optimizations.", "",
              f"Lean Rust baseline linked flash: {result['cases']['rust-lean-base']['metrics']['linked_flash']:,} bytes; difference from C baseline: {lean_base['fixed_rust_minus_c']['linked_flash']:+,}; change from diagnostic Rust baseline: {lean_base['change_from_diagnostic_reference']['linked_flash']:+,}.", "",
              "| Lean full image | Pipeline increment above lean baseline | Policy change from matching diagnostic source | Increment above C |",
              "| --- | ---: | ---: | ---: |"]
    for case, values in policies.items():
        if case.endswith("base"):
            continue
        lines.append(f"| {case} | {values['pipeline_increment']['linked_flash']:,} | "
                     f"{values['change_from_diagnostic_reference']['linked_flash']:+,} | {values['increment_over_c']['linked_flash']:+,} |")
    lines += ["", "## All added target images", "",
              "| Image | Linked flash | Static RAM | Unpadded image |",
              "| --- | ---: | ---: | ---: |"]
    for case in VARIANTS:
        values = result["cases"][case]["metrics"]
        lines.append("| " + case + " | " + " | ".join(f"{values[key]:,}" for key in reporter.METRICS) + " |")
    lines += ["", f"All {len(CASES)} target images passed the independent 61-case corpus oracle, identical native configuration/common-helper checks, ABI checks and applicable windowed-stack guards. Normal-behavior agreement does not qualify Rust panic reporting. The complete per-case resources, exact overlays and separate baseline deltas are retained in cost-comparison.json.", ""]
    markdown = "\n".join(lines)
    (out / "cost-comparison.md").write_text(markdown)
    print(markdown)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("phase", choices=("host", "target", "run", "report"))
    parser.add_argument("--out", type=Path, required=True)
    args = parser.parse_args()
    out = args.out.resolve()
    if args.phase in ("host", "target"):
        out.mkdir(parents=True, exist_ok=False)
    try:
        if args.phase in ("host", "target"):
            build(args.phase, out)
        else:
            {"run": execute, "report": report}[args.phase](out)
    except Exception as error:
        save(out / ("cost-" + args.phase + "-failure.json"), {"phase": args.phase, "error": str(error)})
        raise


if __name__ == "__main__":
    main()
