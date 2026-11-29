#!/usr/bin/env python3
"""Build the four isolated controls; never launch an emulator or flash a board."""
import argparse
import hashlib
import importlib.util
import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import sys

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[1]
PROFILE = "gnss-language-comparison"
BASE = "e2f6adc72df5044b6c2219feeff1be28158ff146"
CASES = ("rust-base", "rust-full", "c-base", "c-full")
OBSERVE = ROOT / "tests/ram-footprint-std/ffi/observe.c"


def digest(path):
    return hashlib.sha256(Path(path).read_bytes()).hexdigest()


def save(path, value):
    path.write_text(json.dumps(value, indent=2) + "\n")


def command(argv, log, env=None):
    argv = list(map(str, argv))
    print("Running:", " ".join(argv), flush=True)
    with log.open("w") as stream:
        result = subprocess.run(argv, cwd=ROOT, env=env, stdout=stream,
                                stderr=subprocess.STDOUT)
    if result.returncode:
        print(log.read_text(errors="replace")[-12000:], file=sys.stderr)
        raise subprocess.CalledProcessError(result.returncode, argv)
    return argv


def module(name, path):
    spec = importlib.util.spec_from_file_location(name, path)
    result = importlib.util.module_from_spec(spec)
    sys.modules[name] = result
    spec.loader.exec_module(result)
    return result


def inputs():
    profile = ROOT / "tests/profiles" / (PROFILE + ".toml")
    files = [p for p in HERE.iterdir() if p.is_file() and p.name != "profile.toml"]
    files += [profile, OBSERVE, ROOT / ".github/workflows/gnss-language-comparison.yml",
              ROOT / "tests/profiles/esp32s3-qemu-mock.toml",
              ROOT / "tests/rtos_harness/images.py",
              ROOT / "driver/ubx/src/tests/fixtures/pyubx2-gps-20210201.ubx",
              ROOT / "driver/ubx/src/tests/fixtures/pyubx2-gps-20210201.provenance.json",
              ROOT / "driver/ubx/src/tests/fixtures/LICENSE.pyubx2.txt",
              ROOT / "tools/install-qemu-tools.sh",
              ROOT / "tests/service-footprint/build_c.py",
              ROOT / "tests/service-footprint/relink_rust.py",
              ROOT / "tests/rtos-bench/build.py",
              ROOT / "tests/nuttx-std/run.py",
              ROOT / "tests/nuttx-std/tracker-sim/check_windowed_stack.py"]
    for path in files:
        if path.is_symlink():
            raise ValueError("source input must be a regular repository file")
    identity = subprocess.check_output(
        ["git", "show", "-s", "--format=commit=%H%ntree=%T%nparents=%P"],
        cwd=ROOT, text=True)
    subprocess.run(["git", "merge-base", "--is-ancestor", BASE, "HEAD"],
                   cwd=ROOT, check=True)
    return {"base": BASE, "source": identity,
            "files": {str(p.relative_to(ROOT)): digest(p) for p in sorted(files)}}


def retain_inputs(out, identity):
    save(out / "inputs.json", identity)
    for relative in identity["files"]:
        destination = out / "source" / relative
        destination.parent.mkdir(parents=True, exist_ok=True)
        shutil.copy2(ROOT / relative, destination)


def check_inputs(identity):
    if inputs() != identity:
        raise ValueError("experiment source inputs changed during the build")


def host(out):
    import oracle
    identity = inputs()
    retain_inputs(out, identity)
    command([sys.executable, HERE / "corpus.py", "--check"], out / "corpus.log")
    native = out / "runner.o"
    cflags = ["-std=c11", "-D_POSIX_C_SOURCE=200809L", "-Os", "-fno-lto",
              "-ffunction-sections", "-fdata-sections", "-Wall", "-Wextra", "-Werror"]
    command(["gcc", *cflags, "-c", HERE / "runner.c", "-o", native], out / "runner-build.log")
    versions = {}
    for compiler in ("gcc", "rustc"):
        flag = "--verbose" if compiler == "rustc" else "-v"
        versions[compiler] = subprocess.check_output(
            [compiler, "--version", flag], stderr=subprocess.STDOUT, text=True)
    save(out / "toolchains.json", versions)
    for case in CASES:
        directory = out / case
        directory.mkdir()
        binary = directory / "app"
        if case.startswith("rust"):
            source = HERE / ("baseline.rs" if case.endswith("base") else "main.rs")
            argv = ["rustc", "--edition=2021", "--crate-name", case.replace("-", "_"),
                    "-Copt-level=s", "-Clto=fat", "-Ccodegen-units=1", "-Cpanic=abort",
                    "-Cdebuginfo=0", "-C", "link-arg=" + str(native),
                    source, "-o", binary]
        else:
            source = HERE / ("baseline.c" if case.endswith("base") else "pipeline.c")
            argv = ["gcc", *cflags, HERE / "entry.c", source, native,
                    "-Wl,--gc-sections", "-o", binary]
        actual = command(argv, directory / "build.log")
        command([binary], directory / "console.log")
        behavior = oracle.verify((directory / "console.log").read_text(),
                                 baseline=case.endswith("base"))
        save(directory / "behavior.json", behavior)
        save(directory / "build.json", {"domain": "host-functional", "case": case,
             "command": actual, "image_sha256": digest(binary),
             "console_sha256": digest(directory / "console.log")})
        check_inputs(identity)
    print("PASS: four host controls agree with the independent oracle", flush=True)


def windowed_guard(elf, disassembly, destination):
    """Reuse the tracker guard's ranges/decoding with this fixture's real entry."""
    guard = module("gnss_windowed_guard",
                   ROOT / "tests/nuttx-std/tracker-sim/check_windowed_stack.py")
    text = guard.disassemble(str(elf), "xtensa-esp32s3-elf-objdump",
                             "xtensa-esp32s3-elf-objcopy")
    disassembly.write_text(text)
    functions = {}
    for line in text.splitlines():
        match = guard.FUNCTION.match(line)
        if match:
            start, size = (int(v, 16) for v in match.groups())
            functions[start] = max(functions.get(start, start), start + size)
    symbol, start, end, windowed, found = None, 0, 0, False, False
    frames = {}
    for line in text.splitlines():
        match = guard.SYMBOL.fullmatch(line)
        if match:
            symbol = match[2] if "::" in match[2] or match[2] in ("aiding_run", "aiding_layout", "main") else None
            start = int(match[1], 16)
            end = functions.get(start, start)
            windowed = False
        elif symbol:
            address = guard.ADDRESS.match(line)
            entry = guard.ENTRY.match(line)
            if entry and end == start:
                raise ValueError("windowed Rust function has no final ELF range: " + symbol)
            if not address or not start <= int(address[1], 16) < end:
                continue
            if entry:
                windowed = True
                found |= symbol == "aiding_run"
                frames[symbol] = int(line.split(",")[-1].strip(), 0)
            elif windowed and guard.SP_ARITHMETIC.match(line):
                raise ValueError("unqualified arithmetic stack update: " + line)
    if not found:
        raise ValueError("isolated Rust aiding_run windowed entry is missing")
    save(destination, {"status": "passed", "required_entry": "aiding_run",
         "fixed_frames_bytes": frames,
         "scope": "fixed frames and windowed-ABI arithmetic-SP guard; not runtime high water"})


def retain_common_helpers(directory, archive):
    """Gate the common C boundary using emitted code, not source similarity."""
    images = module("gnss_image_sections", ROOT / "tests/rtos_harness/images.py")
    # NuttX retains intermediate and registration-renamed copies in the app
    # directory. Read the exact members selected by the final native link.
    linked = set(re.findall(r"libapps\.a\(([^)]+)\)", (directory / "firmware.map").read_text()))
    symbols = subprocess.check_output(
        ["xtensa-esp32s3-elf-nm", "-A", "--defined-only", archive], text=True)
    objects = {}
    for name, entry in (("runner", "bench_main"), ("observer", "ram_probe_stack")):
        members = set(re.findall(r":([^:\n]+):\s*[0-9a-fA-F]+\s+[TtWw]\s+" + entry + r"$", symbols, re.M)) & linked
        if len(members) != 1:
            raise ValueError("expected one linked archive member defining " + entry + ": " + repr(sorted(members)))
        objects[name] = members.pop()
    save(directory / "common-native-origin.json", {"archive_sha256": digest(archive), "members": objects})
    fingerprints = {}
    for name, member in objects.items():
        retained = directory / ("common-" + name + ".o")
        retained.write_bytes(subprocess.check_output(["xtensa-esp32s3-elf-ar", "p", archive, member]))
        output = directory / ("common-" + name + "-layout.txt")
        command(["xtensa-esp32s3-elf-readelf", "-W", "-S", "-r", retained], output)
        text = output.read_text()
        sections = images.parse_sections(text)
        if any(s["name"].startswith(".gnu.lto") for s in sections):
            raise ValueError("common native helper crossed the no-LTO boundary")
        data = retained.read_bytes()
        selected = {s["name"]: {"type": s["type"], "flags": s["flags"], "size": s["size"],
                    "sha256": None if s["type"] == "NOBITS" else hashlib.sha256(
                        data[s["offset"]:s["offset"] + s["size"]]).hexdigest()}
                    for s in sections if "A" in s["flags"] or s["name"] in (".xt.prop", ".xt.lit")}
        relocations, current = {}, None
        for line in text.splitlines():
            header = re.match(r"Relocation section '(\.rela?)([^']+)'", line)
            if header:
                current = header[2] if header[2] in selected else None
                if current:
                    relocations[current] = []
            elif current:
                relocation = re.match(r"\s*([0-9a-fA-F]+)\s+[0-9a-fA-F]+\s+(R_\S+)\s+(.*)", line)
                if relocation:
                    # Symbol-table indices and file/debug names do not affect
                    # emitted code; retain target names, values and addends.
                    relocations[current].append(list(relocation.groups()))
        fingerprints[name] = {"sections": selected, "relocations": relocations}
    save(directory / "common-native.json", fingerprints)


def retain_frontend(directory, work):
    """Keep partial-link/compiler evidence even when the final native link fails."""
    evidence = directory / "frontend"
    evidence.mkdir(exist_ok=True)
    if work.exists():
        for path in work.iterdir():
            if path.is_file() and path.suffix in (".json", ".jsonl", ".txt", ".config", ".sha256", ".map", ".elf"):
                shutil.copy2(path, evidence / path.name)


def retain_target(directory, work, language, archive):
    if language == "rust":
        native = work / "nuttx"
        sources = {"firmware.elf": native / "nuttx", "firmware.bin": native / "nuttx.bin",
                   "firmware.merged.bin": native / "nuttx.merged.bin",
                   "firmware.map": native / "nuttx.map", "resolved.config": work / "resolved.config"}
    else:
        sources = {"firmware.elf": work / "c.elf", "firmware.bin": work / "c.unpadded.bin",
                   "firmware.merged.bin": work / "c.merged.bin",
                   "firmware.map": work / "c-final.map", "resolved.config": work / "resolved.config"}
    for name, source in sources.items():
        shutil.copy2(source, directory / name)
    configuration = set((directory / "resolved.config").read_text().splitlines())
    for expected in ("CONFIG_FS_TMPFS=y", 'CONFIG_LIBC_TMPDIR="/tmp"'):
        if expected not in configuration:
            raise ValueError("frozen board tmpfs setup is missing: " + expected)
    retain_common_helpers(directory, archive)
    elf = directory / "firmware.elf"
    for args, name in [(["readelf", "-W", "-h", "-l", "-S"], "sections.txt"),
                       (["nm", "-S", "--size-sort", "--demangle"], "symbols-demangled.txt")]:
        command(["xtensa-esp32s3-elf-" + args[0], *args[1:], elf], directory / name)
    if language == "rust":
        windowed_guard(elf, directory / "disassembly.txt", directory / "windowed-stack.json")
    else:
        command(["xtensa-esp32s3-elf-objdump", "-d", "-C", "-t", elf], directory / "disassembly.txt")
    save(directory / "artifacts.json", {p.name: digest(p) for p in directory.iterdir() if p.is_file()})


def target(out):
    identity = inputs()
    retain_inputs(out, identity)
    command([sys.executable, HERE / "corpus.py", "--check"], out / "corpus.log")
    work = ROOT / "target/gnss-language-work"
    environment = os.environ.copy()
    # This makes the shared native callback boundary explicit. C pipeline code
    # is one translation unit; both implementations call the same native runner.
    # Match the established native C fixture's standard and harmless test macro.
    environment["NXRS_TARGET_C_FLAGS"] = "-std=c11 -DTM_TEST_DURATION=1 -Os -fno-lto"
    environment["EXTRAFLAGS"] = "-fno-lto"
    for key in ("CFLAGS", "CXXFLAGS", "CPPFLAGS", "LDFLAGS", "RUSTFLAGS", "CARGO_ENCODED_RUSTFLAGS"):
        environment.pop(key, None)
    toolchains = {
        "launcher_rustc": subprocess.check_output([environment.get("RUSTC", "rustc"), "--version", "--verbose"], text=True),
        "c_compiler": subprocess.check_output(["xtensa-esp32s3-elf-gcc", "--version"], text=True),
        "common_native_flags": {key: environment[key] for key in ("NXRS_TARGET_C_FLAGS", "EXTRAFLAGS")},
        "scope": "supported Rust/LLVM versus C/GCC; not a same-backend language isolation"}
    save(out / "toolchains.json", toolchains)
    for case in CASES[:2]:
        directory = out / case
        directory.mkdir()
        argv = ["cargo", "+1.100.0", "nxrs", "build", "--manifest-path", HERE / "Cargo.toml",
                "--bin", "aiding-" + case, "--profile", PROFILE,
                "--command", "aidingbench", "--stack-size", "16384",
                "--target-c-source", HERE / "runner.c", "--target-c-source", OBSERVE,
                "--out", work, "--clean"]
        try:
            actual = command(argv, directory / "build.log", environment)
        finally:
            retain_frontend(directory, work)
        retain_target(directory, work, "rust", work / "nuttx/staging/libapps.a")
        # The frontend selects its private, patched target SDK. The launcher
        # rustc above is not sufficient evidence of which compiler built it.
        target_version = subprocess.check_output(
            [work / "toolchain/bin/rustc", "--version", "--verbose"], text=True)
        provenance = (work / "provenance.txt").read_text()
        for expected in ("size_optimized=1", "trace_only_backtrace=1", "panic_immediate_abort=0"):
            if expected not in provenance.splitlines():
                raise ValueError("frontend did not retain the frozen release policy: " + expected)
        if target_version.strip() not in provenance:
            raise ValueError("selected target compiler disagrees with frontend provenance")
        if "target_rustc" in toolchains and toolchains["target_rustc"] != target_version:
            raise ValueError("target Rust compiler changed between controls")
        toolchains["target_rustc"] = target_version
        save(out / "toolchains.json", toolchains)
        save(directory / "build.json", {"domain": "nuttx-target", "case": case,
             "command": actual, "checkout_path": str(ROOT), "build_path": str(work)})
        check_inputs(identity)
    baseline = out / "rust-full/resolved.config"
    for case in CASES[2:]:
        directory = out / case
        directory.mkdir()
        native = directory / "native"
        implementation = HERE / ("baseline.c" if case.endswith("base") else "pipeline.c")
        argv = [sys.executable, ROOT / "tests/service-footprint/build_c.py",
                "--nuttx", work / "nuttx", "--apps", work / "apps",
                "--baseline-config", baseline, "--platform", PROFILE,
                "--source", HERE / "entry.c", "--target-c-source", HERE / "runner.c",
                "--target-c-source", implementation, "--target-c-source", OBSERVE,
                "--target-c-header", HERE / "contract.h", "--target-c-header", HERE / "fixtures.h",
                "--target-c-header", HERE / "fixture_schema.h",
                "--command", "aidingbench", "--stack-size", "16384", "--c-opt-level", "s",
                "--reuse-kernel", "--out", native]
        actual = command(argv, directory / "build.log", environment)
        retain_target(directory, native, "c", work / "nuttx/staging/libapps.a")
        save(directory / "build.json", {"domain": "nuttx-target", "case": case,
             "command": actual, "checkout_path": str(ROOT), "build_path": str(work)})
        check_inputs(identity)
    print("PASS: four complete target images retained; runtime is a separate step", flush=True)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("kind", choices=("host", "target"))
    parser.add_argument("--out", type=Path, required=True)
    args = parser.parse_args()
    out = args.out.resolve()
    out.mkdir(parents=True, exist_ok=False)
    try:
        {"host": host, "target": target}[args.kind](out)
    except Exception as error:
        save(out / "failure.json", {"kind": args.kind, "error": str(error)})
        raise


if __name__ == "__main__":
    main()
