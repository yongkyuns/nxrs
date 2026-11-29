#!/usr/bin/env python3
"""Read-only size attribution for the four retained GNSS experiment images.

Uses only Python's standard library. This is an accounting calculation, not a
build, test runner, or substitute for the experiment's runtime qualification.
"""

import argparse
import collections
import hashlib
import json
from pathlib import Path
import re
import struct


GROUP_DEFINITIONS = {
    "application": "aiding_run; Rust names containing pipeline; C calendar/current_day/time_at/make_initial/read_exact/write_all/crc_update/be32 (including compiler suffixes). These bodies include inlined library helpers and safety checks; this is NOT pure algorithm or language-tax attribution.",
    "native_fsync": "The native function named fsync, used by both implementations.",
    "abi_layout": "The function named aiding_layout.",
    "std_filesystem": "Remaining Rust names containing std::sys::fs, std::fs::, or small_c_string.",
    "path_cstring": "Remaining Rust names containing ffi::c_str, including cleanup specializations.",
    "io_error": "Remaining Rust names containing StringError or io::error, including ownership and error trait methods.",
    "vec_growth": "Remaining Rust names containing RawVec.",
    "thread_reshaping": "Remaining Rust names containing Thread.",
    "panic": "Remaining Rust names containing panicking.",
    "formatting": "Remaining Rust names containing ::fmt. Error-related formatters remain in io_error by the preceding rule.",
    "other": "All remaining changed function names. No semantic attribution is assumed.",
}
C_APP_NAMES = {
    "calendar", "current_day", "time_at", "make_initial", "read_exact",
    "write_all", "crc_update", "be32",
}


def check(condition, message):
    if not condition:
        raise ValueError(message)


def normalize(name):
    return name.replace("aiding_rust_full", "aiding_rust").replace(
        "aiding_rust_base", "aiding_rust"
    )


def body_group(name, language):
    if name == "aiding_run" or (language == "rust" and "pipeline" in name):
        return "application"
    if language == "c" and name.split("$", 1)[0] in C_APP_NAMES:
        return "application"
    if name == "fsync":
        return "native_fsync"
    if name == "aiding_layout":
        return "abi_layout"
    if language == "rust":
        for needles, group in (
            (("std::sys::fs", "std::fs::", "small_c_string"), "std_filesystem"),
            (("ffi::c_str",), "path_cstring"),
            (("StringError", "io::error"), "io_error"),
            (("RawVec",), "vec_growth"),
            (("Thread",), "thread_reshaping"),
            (("panicking",), "panic"),
            (("::fmt",), "formatting"),
        ):
            if any(needle in name for needle in needles):
                return group
    return "other"


def elf_functions(path, nm_path):
    data = path.read_bytes()
    check(data[:6] == b"\x7fELF\x01\x01", f"Expected ELF32 little endian: {path}")
    hdr = struct.unpack_from("<16sHHIIIIIHHHHHH", data)
    sh = [struct.unpack_from("<IIIIIIIIII", data, hdr[6] + i * hdr[11])
          for i in range(hdr[12])]
    strings_header = sh[hdr[13]]
    section_names = data[strings_header[4]:strings_header[4] + strings_header[5]]

    def cstr(table, offset):
        return table[offset:].split(b"\0", 1)[0].decode("utf-8", "replace")

    names = [cstr(section_names, s[0]) for s in sh]
    allocated = {names[i]: s[5] for i, s in enumerate(sh)
                 if s[1] == 1 and s[2] & 2 and s[5]}
    demangled = collections.defaultdict(set)
    for line in nm_path.read_text().splitlines():
        match = re.match(r"^([0-9a-fA-F]+)\s+([0-9a-fA-F]+)\s+\S\s+(.+)$", line)
        if match:
            demangled[int(match[1], 16), int(match[2], 16)].add(match[3])
    ranges = {}
    for s in sh:
        if s[1] != 2:  # SHT_SYMTAB
            continue
        strings = sh[s[6]]
        table = data[strings[4]:strings[4] + strings[5]]
        for offset in range(s[4], s[4] + s[5], s[9]):
            name, address, size, info, _, index = struct.unpack_from("<IIIBBH", data, offset)
            if info & 15 != 2 or not size or index >= len(sh) or not sh[index][2] & 4:
                continue
            section = sh[index]
            check(section[3] <= address and address + size <= section[3] + section[5],
                  f"Function outside executable section: {path}: {cstr(table, name)}")
            key = address, size, names[index]
            row = ranges.setdefault(key, {"address": address, "size": size,
                                         "section": names[index], "raw": set()})
            row["raw"].add(cstr(table, name))
    rows = sorted(ranges.values(), key=lambda row: row["address"])
    for a, b in zip(rows, rows[1:]):
        check(a["address"] + a["size"] <= b["address"], f"Overlapping functions in {path}")
    for row in rows:
        row["raw"] = sorted(row["raw"])
        row["names"] = sorted(demangled.get((row["address"], row["size"]), row["raw"]))
        row["identity"] = " | ".join(sorted({normalize(n) for n in row["names"]}))
    return allocated, rows


def map_text_accounting(path):
    text = path.read_text()
    start = re.search(r"^\.flash\.text\s+0x[0-9a-f]+\s+0x[0-9a-f]+.*$", text, re.M)
    check(start is not None, f"Missing .flash.text in {path}")
    chunk = text[start.end():]
    stop = re.search(r"^\S", chunk, re.M)
    if stop:
        chunk = chunk[:stop.start()]
    totals = collections.Counter()
    pending = None
    for line in chunk.splitlines():
        section = re.match(r"^ (\.[^\s]+|\*fill\*)\s*(.*)$", line)
        if section:
            pending, tail = section.groups()
        else:
            tail = line.lstrip()
        if pending:
            entry = re.match(r"0x[0-9a-f]+\s+(0x[0-9a-f]+)(?:\s|$)", tail)
            if entry:
                group = ("literals" if pending.startswith(".literal") else
                         "text" if pending.startswith(".text") else
                         "padding" if pending == "*fill*" else "other")
                totals[group] += int(entry[1], 16)
                pending = None
    return dict(totals)


def analyze_case(directory):
    allocated, functions = elf_functions(directory / "firmware.elf", directory / "symbols-demangled.txt")
    mapped = map_text_accounting(directory / "firmware.map")
    flash_bodies = sum(f["size"] for f in functions if f["section"] == ".flash.text")
    check(sum(mapped.values()) == allocated[".flash.text"], f"Map sum mismatch: {directory}")
    check(mapped.get("text", 0) >= flash_bodies, f"Function bodies exceed .text inputs: {directory}")
    check(mapped.get("other", 0) == 0, f"Unknown flash text inputs: {directory}")
    ledger = {
        "flash_text_function_bodies": flash_bodies,
        "flash_text_outside_function_ranges": mapped.get("text", 0) - flash_bodies,
        "flash_text_literals": mapped.get("literals", 0),
        "flash_text_padding": mapped.get("padding", 0),
        "flash_rodata": allocated[".flash.rodata"],
        "other_allocated_progbits": sum(size for name, size in allocated.items()
                                        if name not in (".flash.text", ".flash.rodata")),
    }
    ledger["allocated_flash_payload"] = sum(ledger.values())
    check(ledger["allocated_flash_payload"] == sum(allocated.values()), "Payload sum mismatch")
    return {
        "inputs_sha256": {name: hashlib.sha256((directory / name).read_bytes()).hexdigest()
                          for name in ("firmware.elf", "firmware.map", "symbols-demangled.txt")},
        "allocated_progbits_sections": allocated,
        "ledger": ledger,
        "deduplicated_function_ranges": len(functions),
        "all_function_body_bytes": sum(f["size"] for f in functions),
    }, functions


def subtract(after, before):
    return {key: after.get(key, 0) - before.get(key, 0) for key in sorted(after.keys() | before.keys())}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--evidence", required=True, type=Path)
    parser.add_argument("--out", type=Path)
    args = parser.parse_args()
    evidence = args.evidence.resolve()
    output = args.out or evidence / "attribution.json"
    result = {
        "schema_version": 1,
        "calculation_sha256": hashlib.sha256(Path(__file__).read_bytes()).hexdigest(),
        "evidence_directory": str(evidence),
        "method": {
            "qualification": "Read-only accounting; runtime qualification is supplied separately by the experiment report.",
            "payload": "Sum of all nonempty SHF_ALLOC SHT_PROGBITS ELF sections, excluding NOBITS and unallocated/debug sections.",
            "functions": "Nonempty ELF STT_FUNC symbols within executable sections; exact (address,size,section) aliases deduplicated; any other overlapping ranges rejected.",
            "identity": "Demangled names from retained nm output; alias sets sorted/joined; aiding_rust_base/full normalized to aiding_rust; distinct ranges with the same identity summed before subtraction.",
            "text": "GNU link-map input .text, .literal, and *fill* entries independently summed and reconciled against ELF .flash.text. Text input bytes outside ELF function ranges are retained as an explicit residual, never attributed to named functions.",
            "limits": "Named groups are qualified attribution, not exhaustive pure language overhead. Application bodies contain inlined library helpers, safety checks, and compiler decisions. The experiment also compares toolchains and library APIs.",
            "group_rules_in_order": GROUP_DEFINITIONS,
        },
        "cases": {}, "deltas": {},
    }
    all_ranges = {}
    for case in ("c-base", "c-full", "rust-base", "rust-full"):
        result["cases"][case], all_ranges[case] = analyze_case(evidence / case)
    for language in ("c", "rust"):
        base, full = language + "-base", language + "-full"
        indexed = {}
        for case in (base, full):
            indexed[case] = collections.defaultdict(list)
            for row in all_ranges[case]:
                indexed[case][row["identity"]].append(row)
        rows, groups = [], collections.Counter()
        for name in sorted(indexed[base].keys() | indexed[full].keys()):
            before, after = indexed[base].get(name, []), indexed[full].get(name, [])
            old, new = sum(r["size"] for r in before), sum(r["size"] for r in after)
            if old != new:
                group = body_group(name, language)
                groups[group] += new - old
                rows.append({"name": name, "before": old, "after": new, "delta": new - old,
                             "group": group, "before_ranges": before, "after_ranges": after})
        body_delta = result["cases"][full]["all_function_body_bytes"] - result["cases"][base]["all_function_body_bytes"]
        check(sum(r["delta"] for r in rows) == body_delta, "Function delta mismatch")
        result["deltas"][language] = {
            "ledger": subtract(result["cases"][full]["ledger"], result["cases"][base]["ledger"]),
            "all_function_body_bytes": body_delta,
            "body_groups": dict(sorted(groups.items())),
            "named_body_deltas": sorted(rows, key=lambda row: (-row["delta"], row["name"])),
        }
    result["relative_difference_rust_minus_c"] = subtract(result["deltas"]["rust"]["ledger"], result["deltas"]["c"]["ledger"])
    output.write_text(json.dumps(result, indent=2) + "\n")
    print(json.dumps({"output": str(output), "c": result["deltas"]["c"]["ledger"],
                      "rust": result["deltas"]["rust"]["ledger"],
                      "relative_difference": result["relative_difference_rust_minus_c"]}, indent=2))


if __name__ == "__main__":
    main()
