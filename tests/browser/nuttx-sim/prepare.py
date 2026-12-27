"""Prepare private Rust sources and compile flags for the SIM feasibility test."""
import hashlib
import json
from pathlib import Path
import shlex
import shutil
import sys
import tarfile
import tomllib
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
# Use the workspace's locked libc archive, including its published checksum.
# Otherwise an updated product dependency bypasses the patched local crate.
[libc] = [package for package in tomllib.loads((root / "Cargo.lock").read_text())["package"]
          if package["name"] == "libc" and "checksum" in package]
version = libc["version"]
archive = out / f"libc-{version}.crate"
cached = list((Path.home() / ".cargo/registry/cache").glob(f"*/libc-{version}.crate"))
if cached:
    shutil.copyfile(cached[0], archive)
else:
    urllib.request.urlretrieve(f"https://static.crates.io/crates/libc/libc-{version}.crate", archive)
if hashlib.sha256(archive.read_bytes()).hexdigest() != libc["checksum"]:
    raise ValueError("unexpected libc archive digest")
with tarfile.open(archive) as source:
    source.extractall(library, filter="data")
(library / f"libc-{version}").rename(library / "libc-nuttx")
replace(library / "libc-nuttx/src/unix/nuttx/mod.rs",
        'target_arch = "riscv32", target_arch = "riscv64"',
        'target_arch = "riscv32", target_arch = "riscv64", target_arch = "wasm32"')
replace(library / "Cargo.toml", "rustc-std-workspace-std = { path = 'rustc-std-workspace-std' }",
        "rustc-std-workspace-std = { path = 'rustc-std-workspace-std' }\nlibc = { path = 'libc-nuttx' }")
# Localize the private standard-library lock too: rust-src can pin an older
# registry release than the product workspace, resolving a second unpatched libc.
def localize_libc_lock(lock):
    blocks = lock.read_text().split("[[package]]")
    selected = [i for i, block in enumerate(blocks) if '\nname = "libc"\n' in block]
    if len(selected) != 1:
        raise ValueError("expected one locked libc")
    i = selected[0]
    blocks[i] = "".join(f'version = "{version}"\n' if line.startswith("version = ") else line
                        for line in blocks[i].splitlines(keepends=True)
                        if not line.startswith(("source = ", "checksum = ")))
    lock.write_text("[[package]]".join(blocks))


localize_libc_lock(library / "Cargo.lock")
wrapper = out / "rustc-probe"
wrapper.write_text(f'#!/bin/sh\nexec {shlex.quote(str(rustc))} --sysroot {shlex.quote(str(out / "rust-sdk"))} "$@"\n')
wrapper.chmod(0o755)
for name in ("prepare", "app"):
    dest = out / name
    shutil.copytree(fixture / name / "src", dest / "src")
    manifest = (fixture / name / "Cargo.toml.in").read_text().replace("@ROOT@", str(root))
    if name == "app":
        # Both Cargo workspaces must select the same patched libc.
        manifest += "\n[patch.crates-io]\nlibc = { path = " + json.dumps(str(library / "libc-nuttx")) + " }\n"
    (dest / "Cargo.toml").write_text(manifest)
    shutil.copyfile(root / "Cargo.lock", dest / "Cargo.lock")
    if name == "app":
        localize_libc_lock(dest / "Cargo.lock")
shutil.copyfile(port_source / "wasm32-nuttx-sim.json", out / "wasm32-nuttx-sim.json")
include = out / "nuttx/include"
context = out / "context"
(out / "native-context.json").write_text(json.dumps({
    "schema": 1, "target": "wasm32-nuttx-sim", "directory": str(out / "nuttx/arch/sim/src"),
    "include": str(include), "config_sha256": hashlib.sha256((include / "nuttx/config.h").read_bytes()).hexdigest(),
    **{name: shlex.split((context / f"{name}.txt").read_text()) for name in ("cc", "ar", "cflags")},
}))
