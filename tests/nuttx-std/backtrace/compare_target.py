#!/usr/bin/env python3
"""Compare actual linked CoreS3 backtrace code and static section/frame costs."""
import argparse
import hashlib
import importlib.util
import json
from pathlib import Path
import re
import subprocess
import sys

ROOT = Path(__file__).resolve().parents[3]
sys.path.insert(0, str(ROOT / "tests"))
from rtos_harness.images import esp_idf_section_accounting, parse_sections

spec = importlib.util.spec_from_file_location(
    "windowed_stack", ROOT / "tests/nuttx-std/tracker-sim/check_windowed_stack.py"
)
stack = importlib.util.module_from_spec(spec)
spec.loader.exec_module(stack)
BACKTRACE = "<<std::sys::backtrace::BacktraceLock>::print::DisplayBacktrace as core::fmt::Display>::fmt"
PRODUCT = (
    "nxrs_motion_tracker::runtime::track",
    "nxrs_motion_tracker::runtime::run",
    "nxrs_motion_tracker::communications::serve",
)
ENTRY = re.compile(r"\bentry\s+a1,\s*(0x[0-9a-f]+|[0-9]+)\b")


def digest(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()


def inspect(elf, image_path, sysroot):
    text = stack.disassemble(elf, "xtensa-esp32s3-elf-objdump", "xtensa-esp32s3-elf-objcopy")
    stack.check_windowed_stack(text)
    sizes = {}
    for line in text.splitlines():
        match = stack.FUNCTION.match(line)
        if match:
            address, size = (int(value, 16) for value in match.groups())
            sizes[address] = max(sizes.get(address, 0), size)
    functions = {}
    selected = None
    for line in text.splitlines():
        match = stack.SYMBOL.fullmatch(line)
        if match:
            address, name = int(match[1], 16), match[2]
            wanted = (
                any(name == item or name.startswith(item + "::<") for item in PRODUCT) or name == BACKTRACE
                or name.startswith("nxrs_motion_tracker::health::")
                or name.startswith("core::fmt::float::float_to_decimal_common_exact::<")
                or name.startswith("core::fmt::float::float_to_decimal_common_exact_full::<")
                or name == "core::fmt::float::float_to_decimal_bounded"
                or name.startswith("core::fmt::float::float_to_decimal_bounded::<")
                or name.startswith("core::fmt::float::float_to_exponential_common_exact::<")
            )
            selected = name if wanted else None
            if selected:
                if selected in functions or not sizes.get(address):
                    raise ValueError(f"missing or ambiguous function extent: {name}")
                functions[selected] = {"address": address, "symbol_bytes": sizes[address], "instructions": []}
        elif selected:
            match = stack.ADDRESS.match(line)
            row = functions[selected]
            if match and row["address"] <= int(match[1], 16) < row["address"] + row["symbol_bytes"]:
                row["instructions"].append(line)
    for name in (BACKTRACE, PRODUCT[0], PRODUCT[2]):
        if not any(key == name or key.startswith(name + "::<") for key in functions):
            raise ValueError(f"required linked function missing: {name}")
    selected_assembly = []
    for name, row in functions.items():
        body = "\n".join(row.pop("instructions"))
        entries = ENTRY.findall(body)
        if len(entries) != 1:
            raise ValueError(f"expected one windowed entry: {name}")
        row["entry_frame_bytes"] = int(entries[0], 0)
        row["references_getcwd"] = "<getcwd>" in body
        row["references_vec_capacity"] = "alloc::vec::Vec<u8>>::with_capacity_in" in body
        row["references_current_dir"] = "::current_dir" in body
        selected_assembly.append(f"{row['address']:x} <{name}>:\n{body}\n")
    sections_text = subprocess.check_output(["xtensa-esp32s3-elf-readelf", "-W", "-S", str(elf)], text=True)
    sections = parse_sections(sections_text)
    accounting = esp_idf_section_accounting(sections)
    accounting["note"] = (
        "Allocated ELF sections count stored bytes excluding NOBITS and ESP dummy padding. "
        "Static resident RAM counts IRAM/DRAM/BSS/noinit once and excludes address gaps and aliases. "
        "NuttX nuttx.bin length also includes native image packaging alignment. "
        "These are static linked costs, not runtime heap or stack high-water measurements."
    )
    prefix = str(sysroot).encode()
    image = image_path.read_bytes()
    return {
        "elf_sha256": digest(elf),
        "image_sha256": digest(image_path),
        "image_bytes": len(image),
        "accounting": accounting,
        "sections": sections,
        "functions": functions,
        "absent_optional_functions": [name for name in PRODUCT
                                      if not any(key == name or key.startswith(name + "::<") for key in functions)],
        "windowed_stack_guard_passed": True,
        "sysroot_prefix": str(sysroot),
        "sysroot_prefix_bytes": len(prefix),
        "sysroot_prefix_occurrences_in_elf": elf.read_bytes().count(prefix),
        "sysroot_prefix_occurrences_in_image": image.count(prefix),
    }, "\n".join(selected_assembly)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--baseline", type=Path, required=True, help="unchanged final firmware ELF")
    parser.add_argument("--candidate", type=Path, required=True, help="patched final firmware ELF")
    parser.add_argument("--baseline-image", type=Path, required=True)
    parser.add_argument("--candidate-image", type=Path, required=True)
    parser.add_argument("--baseline-sysroot", type=Path, required=True)
    parser.add_argument("--candidate-sysroot", type=Path, required=True)
    parser.add_argument("--output", type=Path, required=True)
    args = parser.parse_args()
    if len(str(args.baseline_sysroot).encode()) != len(str(args.candidate_sysroot).encode()):
        raise ValueError("match source sysroot path byte lengths before attributing section differences")
    baseline, old_assembly = inspect(args.baseline, args.baseline_image, args.baseline_sysroot)
    candidate, new_assembly = inspect(args.candidate, args.candidate_image, args.candidate_sysroot)
    old, new = baseline["functions"][BACKTRACE], candidate["functions"][BACKTRACE]
    if not old["references_getcwd"] or not old["references_vec_capacity"]:
        raise ValueError("baseline does not reproduce the pinned target allocation/filesystem path")
    if any(new[key] for key in ("references_getcwd", "references_vec_capacity", "references_current_dir")):
        raise ValueError("candidate still references the working-directory path")
    if not baseline["sysroot_prefix_occurrences_in_image"] or not candidate["sysroot_prefix_occurrences_in_image"]:
        raise ValueError("expected retained source paths missing; review the path-length control")
    args.output.parent.mkdir(parents=True, exist_ok=True)
    assembly = {}
    for name, contents in (("baseline", old_assembly), ("candidate", new_assembly)):
        path = args.output.with_name(f"{args.output.stem}-{name}.s")
        path.write_text(contents)
        assembly[name] = {"file": path.name, "sha256": digest(path)}
    report = {
        "passed": True,
        "scope": "Actual linked target code, ELF section totals and compiler entry frames; no runtime high-water, allocation count, crash-safety or physical execution claim.",
        "baseline": baseline,
        "candidate": candidate,
        "delta_bytes": {key: candidate["accounting"][key] - baseline["accounting"][key]
                        for key in ("loadbearing_flash_bytes", "resident_ram_bytes")},
        "selected_disassembly": assembly,
    }
    args.output.write_text(json.dumps(report, indent=2) + "\n")
    print(json.dumps({"passed": True, "delta_bytes": report["delta_bytes"],
                      "backtrace_entry_bytes": [old["entry_frame_bytes"], new["entry_frame_bytes"]]}))


if __name__ == "__main__":
    main()
