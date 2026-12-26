"""Prepare private Rust sources and compile flags for the SIM feasibility test."""
import hashlib
import json
from pathlib import Path
import shlex
import shutil
import sys
import tarfile
import urllib.request

root, out, fixture, port_source, rustc = map(Path, sys.argv[1:])
library = out / "rust-sdk/lib/rustlib/src/rust/library"


def replace(path, before, after):
    source = path.read_text()
    if before not in source:
        raise ValueError(f"unexpected pinned source: {path}")
    path.write_text(source.replace(before, after, 1))


replace(
    library / "stdarch/crates/core_arch/src/mod.rs",
    '#[cfg(any(target_family = "wasm", doc))]\n#[doc(cfg(target_family = "wasm"))]\nmod wasm32;',
    '#[cfg(any(target_family = "wasm", target_arch = "wasm32", doc))]\n#[doc(cfg(target_family = "wasm"))]\nmod wasm32;',
)
replace(
    library / "compiler-builtins/compiler-builtins/src/lib.rs",
    'cfg_attr(all(target_family = "wasm"), feature(wasm_numeric_instr))',
    'cfg_attr(any(target_family = "wasm", target_arch = "wasm32"), feature(wasm_numeric_instr))',
)
archive = out / "libc-0.2.189.crate"
cached = list((Path.home() / ".cargo/registry/cache").glob("*/libc-0.2.189.crate"))
if cached:
    shutil.copyfile(cached[0], archive)
else:
    urllib.request.urlretrieve("https://static.crates.io/crates/libc/libc-0.2.189.crate", archive)
if hashlib.sha256(archive.read_bytes()).hexdigest() != "3eaf3ede3fee6db1a4c2ee091bf8a8b4dccdc6d17f656fb07896ee72867612f2":
    raise ValueError("unexpected libc archive digest")
# The exact immutable crate archive is checked above.
with tarfile.open(archive) as source:
    source.extractall(library, filter="data")
(library / "libc-0.2.189").rename(library / "libc-nuttx")
replace(library / "libc-nuttx/src/unix/nuttx/mod.rs",
        'target_arch = "riscv32", target_arch = "riscv64"',
        'target_arch = "riscv32", target_arch = "riscv64", target_arch = "wasm32"')
replace(library / "Cargo.toml", "rustc-std-workspace-std = { path = 'rustc-std-workspace-std' }",
        "rustc-std-workspace-std = { path = 'rustc-std-workspace-std' }\nlibc = { path = 'libc-nuttx' }")
wrapper = out / "rustc-probe"
wrapper.write_text(f'#!/bin/sh\nexec {shlex.quote(str(rustc))} --sysroot {shlex.quote(str(out / "rust-sdk"))} "$@"\n')
wrapper.chmod(0o755)
for name in ("prepare", "app"):
    dest = out / name
    shutil.copytree(fixture / name / "src", dest / "src")
    manifest = (fixture / name / "Cargo.toml.in").read_text().replace("@ROOT@", str(root))
    (dest / "Cargo.toml").write_text(manifest)
    shutil.copyfile(root / "Cargo.lock", dest / "Cargo.lock")
shutil.copyfile(port_source / "wasm32-nuttx-sim.json", out / "wasm32-nuttx-sim.json")
include = out / "nuttx/include"
context = out / "context"
(out / "native-context.json").write_text(json.dumps({
    "schema": 1, "target": "wasm32-nuttx-sim", "directory": str(out / "nuttx/arch/sim/src"),
    "include": str(include), "config_sha256": hashlib.sha256((include / "nuttx/config.h").read_bytes()).hexdigest(),
    **{name: shlex.split((context / f"{name}.txt").read_text()) for name in ("cc", "ar", "cflags")},
}))
