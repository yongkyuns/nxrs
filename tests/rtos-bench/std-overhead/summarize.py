#!/usr/bin/env python3
"""Collect paired comparison receipts into one chart and report dataset."""
import argparse
from datetime import date
import json
from pathlib import Path


COMMON = ("runtime_kind", "native_revisions", "native_patch_receipt_sha256", "gcc_version",
          "rust_version", "llvm_version", "qemu_version")
CASE = ("case", "observation_build", "rust_panic_policy", "network_enabled", "c_float_printf")


def summarize(rows, measured):
    if not rows:
        raise ValueError("no paired comparison receipts")
    identities = {}
    sources = {}
    cases = []
    seen = set()
    for row in rows:
        if any(row[key] != rows[0][key] for key in COMMON):
            raise ValueError("mixed target or toolchain receipts")
        key = tuple(row[name] for name in CASE)
        if key in seen:
            raise ValueError(f"repeated case receipt: {key}")
        seen.add(key)
        cohort = "loopback" if row["network_enabled"] else "float-printf" if row["c_float_printf"] else "base"
        identity = row["sizes"]["matched_kernel_config_sha256"]
        if identities.setdefault(cohort, identity) != identity:
            raise ValueError(f"unmatched {cohort} Kconfig")
        for path, digest in row["source_sha256"].items():
            if sources.setdefault(path, digest) != digest:
                raise ValueError(f"source changed between comparison receipts: {path}")
        cases.append({
            **{name: row[name] for name in CASE},
            **{name: row[name] for name in ("heap_phases", "std_patch_receipt_sha256",
                                           "socket_abi", "image_sha256", "runs")},
            "sections": {
                label: {field: row["sizes"][label][field] for field in ("text_bytes", "data_bytes", "bss_bytes")}
                for label in ("c", "rust_std")
            },
        })
    return {
        "schema": "nxrs-std-overhead-v2",
        "date": measured.isoformat(),
        "profile": "mps2-an521-std-overhead",
        **{key: rows[0][key] for key in COMMON},
        "matched_kernel_config_sha256": identities,
        "physical_timing_qualified": False,
        "fresh_boots": sum(len(runs) for row in cases for runs in row["runs"].values()),
        "heap_phases": ["before", "live", "after"],
        "source_sha256": dict(sorted(sources.items())),
        "cases": cases,
    }


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("receipts", type=Path, nargs="+")
    parser.add_argument("--date", required=True, type=date.fromisoformat)
    parser.add_argument("--out", required=True, type=Path)
    args = parser.parse_args()
    data = summarize([json.loads(path.read_text()) for path in args.receipts], args.date)
    args.out.write_text(json.dumps(data, indent=2) + "\n")
    print(f'{len(data["cases"])} build pairs, {data["fresh_boots"]} fresh boots')


if __name__ == "__main__":
    main()
