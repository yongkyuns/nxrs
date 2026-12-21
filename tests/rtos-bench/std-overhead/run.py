#!/usr/bin/env python3
"""Build and run independent C/POSIX and Rust std images for MPS2 NuttX."""
import argparse
import importlib.util
import json
from pathlib import Path
import re
import subprocess
import sys
from types import SimpleNamespace

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[2]
PROFILE = "mps2-an521-std-overhead"
CASES = ("empty", "fmt-fixed", "fmt-two-sites", "fmt-owned", "fmt-stdout", "fmt-debug", "fmt-float",
         "fs-file", "fs-read", "fs-replace", "vec-reserved", "clock", "thread", "mutex", "channel", "error-kind", "error-owned", "panic", "udp", "tcp")
SOCKET_CASES = ("udp", "tcp")
NETWORK_SYMBOLS = ("NET", "NET_IPv4", "NET_LOOPBACK", "NET_TCP", "NET_UDP",
                   "NET_SOCKOPTS", "NETDEV_LATEINIT", "NET_READAHEAD")
PANIC_FLAGS = {
    "immediate-abort": [],
    "trace-only": ["--trace-only-backtrace"],
    "diagnostics": ["--panic-diagnostics"],
}
HEAP_PHASES = {
    "fmt-fixed": (0, 1, 2),
    "fmt-owned": (0, 1, 2),
    "fmt-stdout": (0, 2),
    "fs-file": (0, 1, 2),
    "fs-read": (0, 1, 2),
    "fs-replace": (0, 2, 2, 2),
    "vec-reserved": (0, 1, 2) * 3,
    "thread": (0, 2),
    "channel": (0, 1, 2),
    "error-kind": (0, 1, 2),
    "error-owned": (0, 1, 2),
    "udp": (0, 1, 2),
    "tcp": (0, 1, 2),
}

sys.path.insert(0, str(HERE.parent))
from build import c_firmware, digest, run, write_image_size
from footprint import compare

spec = importlib.util.spec_from_file_location("nuttx_std_runner", ROOT / "tests/nuttx-std/run.py")
harness = importlib.util.module_from_spec(spec)
spec.loader.exec_module(harness)


def build(case, kind, root, observe, panic_policy, network, float_printf):
    out = root / kind
    if kind == "rust":
        options = ["--manifest-path", HERE / "rust/Cargo.toml", "--bin", case,
                   "--target", PROFILE.replace("-", "_"), "--out", out, "--command", "std_case",
                   "--priority", "100", "--stack-size", "16384", "--size-optimized"]
        if observe:
            options += ["--features", "observe", "--target-c-source", HERE / "c/observe.c"]
        if network:
            for symbol in NETWORK_SYMBOLS:
                options.extend(("--kconfig-enable", symbol))
            for symbol in ("NET_IPv6", "NET_ETHERNET", "NSH_NETINIT", "NETUTILS_NETINIT"):
                options.extend(("--kconfig-disable", symbol))
        else:
            options.extend(("--kconfig-disable", "NET"))
        if float_printf:
            options.extend(("--kconfig-enable", "LIBC_FLOATINGPOINT"))
        run(["cargo", "nxrs", "build", *options, *PANIC_FLAGS[panic_policy]])
        if case in SOCKET_CASES:
            run([sys.executable, ROOT / "tests/nuttx-std/udp/check-abi.py", "--out", out])
        write_image_size("arm-none-eabi-", out / "nuttx/nuttx", out / "image-size.json")
    else:
        out.mkdir()
        c_firmware(SimpleNamespace(platform=PROFILE, suite="std-overhead", case=case,
                                    observe=observe, matched_config=root / "rust/resolved.config",
                                    window_seconds=1, profile="matched"), out)
    return out


def verify(case, mode, text, status, observe, *, fault_kind=None):
    lines = [line.strip() for line in text.splitlines()]
    result = re.findall(r"^NXRS_STATUS_(\d+)\s*$", status, re.M)
    if mode == "fault":
        reported = "std-overhead deliberate panic" in lines and "panicked at" in text
        if fault_kind == "hard-fault":
            if status or not re.search(r"Assertion failed panic:.*arm_hardfault\.c:\d+ task: std_case", text):
                raise ValueError("immediate abort must reach the NuttX hard-fault handler")
            return {"mode": mode, "outcome": "kernel-hard-fault", "status": None, "heap_used_bytes": []}
        if result != ["1"] or "Assertion failed" in text or reported != (fault_kind == "reported-panic"):
            raise ValueError(f"wrong fault outcome: status={result}, panic_reported={reported}")
    elif result != ["0"] or re.search(r"Assertion failed|panicked at|arm_hardfault:", text):
        raise ValueError(f"{case}: application failed: {result} {text!r}")
    if case == "fmt-stdout" and lines.count("samples=42") != 1:
        raise ValueError("incorrect formatted output")
    heap = [re.fullmatch(r"HEAP ([012]) ([0-9a-f]{8})", line)
            for line in lines if line.startswith("HEAP ")]
    if any(row is None for row in heap):
        raise ValueError("malformed heap observation")
    phases = HEAP_PHASES[case] if observe else ()
    if tuple(int(row[1]) for row in heap) != phases:
        raise ValueError("missing, extra or misordered heap observations")
    values = [int(row[2], 16) for row in heap]
    return {"mode": mode, "outcome": fault_kind if mode == "fault" else "returned",
            "status": int(result[0]), "heap_used_bytes": values}


def capture(case, kind, out, observe, panic_policy, fault):
    setup = {
        "fs-file": ("echo sensor=42! > /tmp/std-input",),
        "fs-read": ("echo sensor=42! > /tmp/std-input",),
        "fs-replace": ("echo sensor=42! > /tmp/std-record", "mkdir /tmp/std-directory"),
    }.get(case, ())
    cases = [("normal", "std_case")]
    if case == "vec-reserved" and observe:
        cases.append(("four-live", "std_case four"))
    if fault:
        cases.append(("fault", "std_case fault"))
    fault_kind = "c-abort"
    if kind == "rust":
        fault_kind = "hard-fault" if panic_policy == "immediate-abort" else "reported-panic"
    terminal = ("fault", b"armv8-m/arm_hardfault.c:") if fault_kind == "hard-fault" else None
    rows = []

    def validate(text, status, mode):
        rows.append(verify(case, mode, text, status, observe, fault_kind=fault_kind))

    harness.run_cases(out / "nuttx/nuttx", out / "capture", cases, validate,
                      arm_mps2=True, setup=setup, debug=False, terminal_case=terminal)
    return rows


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("case", choices=CASES)
    parser.add_argument("--out", required=True, type=Path, help="new output directory")
    parser.add_argument("--network-baseline", action="store_true", help="enable IPv4 loopback in the empty pair")
    parser.add_argument("--float-baseline", action="store_true", help="enable floating-point printf in the empty pair")
    parser.add_argument("--observe", action="store_true", help="separate native-heap snapshot build")
    parser.add_argument("--panic-policy", choices=PANIC_FLAGS, default="immediate-abort")
    parser.add_argument("--fault", action="store_true", help="exercise the deliberately fatal branch")
    args = parser.parse_args()
    if args.observe and args.case not in HEAP_PHASES:
        parser.error("heap observations are available for: " + ", ".join(HEAP_PHASES))
    if (args.panic_policy != "immediate-abort" or args.fault) and args.case != "panic":
        parser.error("panic options apply to the panic case only")
    if (args.network_baseline or args.float_baseline) and args.case != "empty":
        parser.error("baseline options are only valid for the empty case")
    if args.network_baseline and args.float_baseline:
        parser.error("choose one baseline option")
    network = args.network_baseline or args.case in SOCKET_CASES
    float_printf = args.float_baseline or args.case == "fmt-float"
    out = args.out.resolve()
    out.mkdir(parents=True)
    rust = build(args.case, "rust", out, args.observe, args.panic_policy, network, float_printf)
    c = build(args.case, "c", out, args.observe, args.panic_policy, network, float_printf)
    record(args.case, rust, c, out, args.observe, args.panic_policy, args.fault,
           network=network, float_printf=float_printf)


def record(case, rust, c, out, observe, panic_policy, fault, *, network=False, float_printf=False):
    sizes = compare(c, rust)
    sizes.pop("interpretation")
    config = set((rust / "resolved.config").read_text().splitlines())
    required = {f"CONFIG_{symbol}=y" for symbol in NETWORK_SYMBOLS} if network else {"# CONFIG_NET is not set"}
    required.add("CONFIG_LIBC_FLOATINGPOINT=y" if float_printf
                 else "# CONFIG_LIBC_FLOATINGPOINT is not set")
    if not required.issubset(config):
        raise ValueError(f"unexpected comparison configuration: {sorted(required - config)}")
    socket_report = None
    if case in SOCKET_CASES:
        path = rust / "socket-abi-report.json"
        abi = json.loads(path.read_text())
        if (not abi["socket_abi_compatible"] or abi["errors"]
                or abi["image_sha256"] != digest(rust / "nuttx/nuttx")):
            raise ValueError("socket ABI evidence did not qualify the Rust image")
        socket_report = {"sha256": digest(path), "observations": len(abi["checks"])}
    native = json.loads((c / "build.json").read_text())
    rust_provenance = (rust / "provenance.txt").read_text().splitlines()
    gcc = native["compiler"].splitlines()[0]
    patches = ("nuttx-patches.json", "nuttx-apps-patches.json")
    if gcc not in rust_provenance or any(digest(c / name) != digest(rust / name) for name in patches):
        raise ValueError("NuttX source, patch or native toolchain mismatch")
    expected_policy = {
        f"panic_immediate_abort={int(panic_policy == 'immediate-abort')}",
        f"trace_only_backtrace={int(panic_policy != 'diagnostics')}",
    }
    if not expected_policy.issubset(rust_provenance):
        raise ValueError("unexpected panic policy in Rust build receipt")
    result = {
        "case": case,
        "runtime_kind": "nuttx-qemu-mps2-an521",
        "network_enabled": network,
        "c_float_printf": float_printf,
        "socket_abi": socket_report,
        "observation_build": observe,
        "heap_phases": HEAP_PHASES[case] if observe else (),
        "rust_panic_policy": panic_policy,
        "sizes": sizes | {"scope": "whole-linked-firmware"},
        "native_revisions": native["revisions"],
        "native_patch_receipt_sha256": {name: digest(c / name) for name in patches},
        "gcc_version": gcc,
        "rust_version": next(line for line in rust_provenance if line.startswith("rustc ")),
        "llvm_version": next(line for line in rust_provenance if line.startswith("LLVM version: ")),
        "std_patch_receipt_sha256": digest(rust / "std-patch.json"),
        "image_sha256": {name: digest(path / "nuttx/nuttx") for name, path in (("c", c), ("rust", rust))},
        "source_sha256": {str(path.relative_to(ROOT)): digest(path) for path in (
            HERE / "c" / (case + ".c"), HERE / "rust/src/bin" / (case + ".rs"),
            HERE / "rust/src/lib.rs", HERE / "rust/Cargo.toml", HERE / "rust/Cargo.lock",
            HERE / "c/observe.h", HERE / "c/observe.c", HERE / "run.py",
            HERE.parent / "build.py", HERE.parent / "footprint.py",
            ROOT / "tests/profiles" / (PROFILE + ".toml"), ROOT / "tests/nuttx-std/run.py",
        )},
        "qemu_version": subprocess.check_output(["qemu-system-arm", "--version"], text=True).splitlines()[0],
        "runs": {name: capture(case, name, path, observe, panic_policy, fault)
                 for name, path in (("c", c), ("rust", rust))},
    }
    if case in SOCKET_CASES:
        checker = ROOT / "tests/nuttx-std/udp/check-abi.py"
        result["source_sha256"][str(checker.relative_to(ROOT))] = digest(checker)
    (out / "comparison.json").write_text(json.dumps(result, indent=2) + "\n")
    print(out / "comparison.json")


if __name__ == "__main__":
    main()
