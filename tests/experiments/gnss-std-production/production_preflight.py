#!/usr/bin/env python3
"""Read-only production std retention audit of existing Xtensa ELF/map evidence.

No compiler or target execution. Exact selected names identify ELF ranges; map
coverage and relocation-anchored final instructions establish retained callers.
The selected bytes locate shared code, not a counterfactual saving.
"""

import argparse
import collections
import hashlib
import importlib.util
import json
from pathlib import Path
import re
import struct
import sys

# Loading the existing parser must not add bytecode files beside input sources.
sys.dont_write_bytecode = True


STRING_ERROR = (
    "<alloc::boxed::Box<dyn core::error::Error + core::marker::Sync + "
    "core::marker::Send> as core::convert::From<alloc::string::String>>"
    "::from::StringError"
)
CONSTRUCTORS = {
    "<core::io::error::Error>::new::<&str>",
    "<core::io::error::Error>::new::<alloc::string::String>",
    "<core::io::error::Error>::new::<cellular::Error>",
}
STRING_CONSTRUCTORS = CONSTRUCTORS - {
    "<core::io::error::Error>::new::<cellular::Error>"
}
UNICODE_MODULES = (
    "grapheme_extend", "default_ignorable_code_point", "cf", "cn_planes_0_3"
)
UNICODE_TABLES = {
    f"core::unicode::unicode_data::{module}::{table}"
    for module in UNICODE_MODULES for table in ("OFFSETS", "SHORT_OFFSET_RUNS")
} | {"core::unicode::unicode_data::white_space::WHITESPACE_MAP"}
GROUPS = {
    "string_error": {
        f"<{STRING_ERROR} as {trait}>::{method}"
        for trait, method in (
            ("core::fmt::Debug", "fmt"), ("core::fmt::Display", "fmt"),
            ("core::error::Error", "type_id"), ("core::error::Error", "description"),
            ("core::error::Error", "cause"), ("core::error::Error", "provide"),
        )
    } | {f"core::ptr::drop_glue::<{STRING_ERROR}>"},
    "custom_owner_and_constructors": CONSTRUCTORS | {
        "alloc::io::error::custom_owner_from_box",
        "alloc::io::error::custom_owner_from_box::drop_box_raw::<core::io::error::Custom>",
        "alloc::io::error::custom_owner_from_box::drop_box_raw::<dyn core::error::Error + core::marker::Sync + core::marker::Send>",
    },
    "unicode_lookup": {
        f"core::unicode::unicode_data::{module}::lookup_slow"
        for module in UNICODE_MODULES
    },
    "char_debug": {"<char>::escape_debug_ext", "<char>::is_assigned"},
    "str_debug": {"<str as core::fmt::Debug>::fmt"},
    "open_options": {
        "<std::fs::OpenOptions>::_open",
        "<std::sys::fs::unix::File>::open::{closure#0}",
    },
}
INDEPENDENT_CALLERS = {
    "motion_tracker::main",
    "<nxrs_motion_tracker::communications::uplink::Endpoint>::parse",
    "<nxrs_motion_tracker::communications::uplink::Modem>::stop",
    "<nxrs_motion_tracker::communications::Communications>::stop",
}


def require(condition, message):
    if not condition:
        raise ValueError(message)


def locate(directory, *candidates):
    for relative in candidates:
        path = directory / relative
        if path.is_file():
            return path
    raise ValueError(f"Missing one of {candidates} in {directory}")


def map_inputs(path):
    """Same GNU-map accounting grammar as the retained reconciliation helper."""
    rows = collections.defaultdict(list)
    section = pending = None
    for line in path.read_text().splitlines():
        heading = re.match(r"^(\.\S+)(?:\s|$)", line)
        if heading:
            section, pending = heading[1], None
        if section not in (".flash.text", ".flash.rodata"):
            continue
        first = re.match(r"^ (\.\S+|\*fill\*)\s*(.*)$", line)
        if first:
            pending, tail = first.groups()
        else:
            tail = line.lstrip()
        entry = re.match(r"(0x[0-9a-f]+)\s+(0x[0-9a-f]+)(?:\s+(.*))?$", tail)
        if pending and entry:
            rows[section].append({"name": pending, "address": int(entry[1], 16),
                                  "size": int(entry[2], 16)})
            pending = None
    return dict(rows)


def containing(rows, address, size):
    matches = [r for r in rows if r["address"] <= address
               and address + size <= r["address"] + r["size"]]
    require(len(matches) == 1, f"Expected one map owner for {address:#x}+{size}")
    return matches[0]


class Elf:
    def __init__(self, path):
        self.data = path.read_bytes()
        require(self.data[:6] == b"\x7fELF\x01\x01", "Expected ELF32 little endian")
        header = struct.unpack_from("<16sHHIIIIIHHHHHH", self.data)
        require(header[2] == 94, "This instruction audit is Xtensa only")
        self.sections = [struct.unpack_from("<IIIIIIIIII", self.data,
                         header[6] + i * header[11]) for i in range(header[12])]

    def read(self, address, size):
        matches = [s for s in self.sections if s[1] == 1 and s[2] & 2
                   and s[3] <= address and address + size <= s[3] + s[5]]
        require(len(matches) == 1, f"Expected one initialized ELF section at {address:#x}")
        section = matches[0]
        offset = section[4] + address - section[3]
        return self.data[offset:offset + size]


def relocations(path):
    rows = collections.defaultdict(list)
    counts = collections.Counter()
    section = None
    for line in path.read_text().splitlines():
        heading = re.match(r"Relocation section '([^']+)'", line)
        if heading:
            section = heading[1]
            counts[section] += 1
            continue
        if section is None:
            continue
        item = re.match(r"^([0-9a-f]{8})\s+[0-9a-f]+\s+(\w+)\s+[0-9a-f]+\s+(.+) \+ ([0-9a-f]+)\s*$", line)
        if item:
            rows[section].append({"offset": int(item[1], 16), "kind": item[2],
                                  "symbol": item[3], "addend": int(item[4], 16)})
    return rows, counts


def resolve_raw(name, raw_index):
    if name in raw_index:
        return raw_index[name]
    # Retained readelf output can abbreviate a long symbol. Accept only an
    # unambiguous prefix of raw ELF symbols identifying one exact alias range.
    found = {id(row): row for raw, row in raw_index.items() if raw.startswith(name)}
    return next(iter(found.values())) if len(found) == 1 else None


def direct_calls(elf, functions, maps, relocation_path):
    rows, counts = relocations(relocation_path)
    raw_index = {raw: row for row in functions for raw in row["raw"]}
    constructors = {raw: row for raw, row in raw_index.items()
                    if set(row["names"]) & CONSTRUCTORS}
    literal_targets = {}
    for section, entries in rows.items():
        if not section.startswith(".rela.literal.") or counts[section] != 1:
            continue
        selected = {}
        for item in entries:
            if item["kind"] != "R_XTENSA_32" or item["addend"] != 0:
                continue
            target = resolve_raw(item["symbol"].removeprefix(".text."), constructors)
            if target is not None:
                selected[item["offset"]] = target
        if selected:
            literal_targets[section.removeprefix(".rela")] = selected
    calls = {}
    examined = nonadjacent = 0
    for section, entries in rows.items():
        if not section.startswith(".rela.text.") or counts[section] != 1:
            continue
        caller = resolve_raw(section.removeprefix(".rela.text."), raw_index)
        if caller is None or caller["section"] != ".flash.text":
            continue
        for item in entries:
            if item["kind"] != "R_XTENSA_SLOT0_OP":
                continue
            matches = [key for key in literal_targets if key.startswith(item["symbol"])]
            if len(matches) != 1:
                continue
            target = literal_targets[matches[0]].get(item["addend"])
            if target is None or item["offset"] + 6 > caller["size"]:
                continue
            address = caller["address"] + item["offset"]
            code = elf.read(address, 6)
            load, following = int.from_bytes(code[:3], "little"), int.from_bytes(code[3:], "little")
            examined += 1
            if load & 15 != 1 or following != (0xe0 | (((load >> 4) & 15) << 8)):
                nonadjacent += 1
                continue
            # PC-relative Xtensa L32R: next aligned PC plus an always-negative
            # 16-bit word displacement. Check the final word against the exact
            # constructor's final ELF address, independently of relocation names.
            literal_address = ((address + 3) & ~3) + (((load >> 8) - 0x10000) << 2)
            literal = elf.read(literal_address, 4)
            require(int.from_bytes(literal, "little") == target["address"],
                    f"Final literal/constructor mismatch at {address:#x}")
            text_owner = containing(maps[".flash.text"], address, 6)
            literal_owner = containing(maps[".flash.text"], literal_address, 4)
            require(text_owner["name"].startswith(".text"), "Call outside map text input")
            require(literal_owner["name"].startswith(".literal"), "Pointer outside map literal input")
            calls[address, target["address"]] = {
                "caller": caller, "target": target,
                "load_address": address, "call_address": address + 3,
                "instructions_hex": code.hex(), "literal_address": literal_address,
                "literal_word_hex": literal.hex(), "text_map_input": text_owner,
                "literal_map_input": literal_owner, "relocation_section": section,
                "relocation_offset": item["offset"], "relocation_literal_offset": item["addend"],
                "known_nonfilesystem_string_root": bool(set(caller["names"]) & INDEPENDENT_CALLERS)
                    and bool(set(target["names"]) & STRING_CONSTRUCTORS),
            }
    return {"calls": list(calls.values()), "examined_reference_sites": examined,
            "nonadjacent_or_unrecognized_sites": nonadjacent,
            "limits": "Only relocation-anchored adjacent L32R/CALLX8 pairs with matching registers and a final mapped literal equal to the target ELF address are proven. Other sites are not claimed as calls. These are static sites, not execution counts."}


def analyze(directory, attribution):
    elf_path = locate(directory, "nuttx/nuttx", "firmware.elf")
    map_path = locate(directory, "nuttx/nuttx.map", "firmware.map")
    nm_path = locate(directory, "symbols-demangled.txt", "frontend/symbols-demangled.txt")
    relocation_path = locate(directory, "rust-relocations.txt", "frontend/rust-relocations.txt")
    allocated, functions = attribution.elf_functions(elf_path, nm_path)
    elf, maps = Elf(elf_path), map_inputs(map_path)
    for section, entries in maps.items():
        require(sum(r["size"] for r in entries) == allocated[section], f"Map sum mismatch: {section}")
    mapped = attribution.map_text_accounting(map_path)
    require(sum(mapped.values()) == allocated[".flash.text"], "Text ledger mismatch")
    groups = {}
    for name, identities in GROUPS.items():
        selected = [row for row in functions if set(row["names"]) & identities]
        raw = {raw for row in selected for raw in row["raw"]}
        text_inputs = [r for r in maps[".flash.text"] if r["name"].removeprefix(".text.") in raw]
        literals = [r for r in maps[".flash.text"] if r["name"].removeprefix(".literal.") in raw]
        for row in selected:
            containing(maps[".flash.text"], row["address"], row["size"])
        groups[name] = {"function_ranges": selected,
                        "body_bytes": sum(r["size"] for r in selected),
                        "exact_name_map_text_bytes": sum(r["size"] for r in text_inputs),
                        "exact_name_map_literal_bytes": sum(r["size"] for r in literals),
                        "text_inputs": text_inputs, "literal_inputs": literals}
    tables = {}
    for line in nm_path.read_text().splitlines():
        match = re.match(r"^([0-9a-fA-F]+)\s+([0-9a-fA-F]+)\s+[dDrR]\s+(.+)$", line)
        if match and match[3] in UNICODE_TABLES:
            address, size, name = int(match[1], 16), int(match[2], 16), match[3]
            key = address, size
            require(key not in tables, "Unexpected aliased Unicode tables; extend canonical ordering")
            data = elf.read(address, size)
            tables[key] = {"name": name, "address": address, "size": size,
                           "sha256": hashlib.sha256(data).hexdigest(),
                           "map_input": containing(maps[".flash.rodata"], address, size)}
    table_rows = sorted(tables.values(), key=lambda r: r["name"])
    calls = direct_calls(elf, functions, maps, relocation_path)
    input_paths = [elf_path, map_path, nm_path, relocation_path]
    provenance = {}
    for name in ("provenance.txt", "source.txt", "std-source.json", "std-patch.json", "resolved-profile.json", "resolved.config"):
        found = next((p for p in (directory / name, directory / "frontend" / name) if p.is_file()), None)
        if found:
            input_paths.append(found)
            if name in ("provenance.txt", "source.txt"):
                provenance[name] = found.read_text()
    return {"directory": str(directory), "provenance": provenance,
            "inputs_sha256": {str(p.relative_to(directory)): hashlib.sha256(p.read_bytes()).hexdigest() for p in input_paths},
            "allocated_payload_bytes": sum(allocated.values()),
            "reconciled_map_sections": {name: allocated[name] for name in maps},
            "selected_groups": groups, "unicode_tables": table_rows,
            "unicode_table_bytes": sum(r["size"] for r in table_rows),
            "unicode_table_payload_sha256": hashlib.sha256(b"".join(elf.read(r["address"], r["size"]) for r in table_rows)).hexdigest(),
            "constructor_call_evidence": calls}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--baseline", required=True, type=Path)
    parser.add_argument("--candidate", required=True, type=Path)
    parser.add_argument("--attribution", required=True, type=Path)
    parser.add_argument("--out", required=True, type=Path)
    args = parser.parse_args()
    spec = importlib.util.spec_from_file_location("retained_attribution", args.attribution)
    attribution = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(attribution)
    cases = {name: analyze(path.resolve(), attribution) for name, path in (
        ("baseline", args.baseline), ("candidate", args.candidate))}
    result = {"schema_version": 1, "method": __doc__,
              "audit_script_sha256": hashlib.sha256(Path(__file__).read_bytes()).hexdigest(),
              "attribution_script_sha256": hashlib.sha256(args.attribution.read_bytes()).hexdigest(),
              "selected_exact_names": {name: sorted(values) for name, values in GROUPS.items()},
              "known_independent_exact_caller_names": sorted(INDEPENDENT_CALLERS),
              "cases": cases}
    args.out.parent.mkdir(parents=True, exist_ok=True)
    args.out.write_text(json.dumps(result, indent=2) + "\n")
    print(json.dumps({"out": str(args.out),
                      "cases": {name: {"unicode_bytes": case["unicode_table_bytes"],
                                         "unicode_hash": case["unicode_table_payload_sha256"],
                                         "proven_constructor_call_sites": len(case["constructor_call_evidence"]["calls"]),
                                         "proven_independent_string_call_sites": sum(row["known_nonfilesystem_string_root"] for row in case["constructor_call_evidence"]["calls"])} for name, case in cases.items()}}, indent=2))


if __name__ == "__main__":
    main()
