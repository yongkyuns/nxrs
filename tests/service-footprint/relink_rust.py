#!/usr/bin/env python3
"""Relink one footprint demo against an already-built NuttX tree.

Serial use only: this mutates the prepared tree, but saves each final artifact
in a new directory. Kernel config, C helpers, std sysroot and profile are fixed.
It never flashes a device and is not a replacement for the deployment builder.
"""
import argparse
import fcntl
import hashlib
import json
import os
from pathlib import Path
import re
import shutil
import subprocess

ROOT = Path(__file__).resolve().parents[2]
TARGET = 'xtensa-esp32s3-nuttx'


def digest(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()


def lock_build_tree(tree):
    """Refuse concurrent mutation before staging helpers or changing config.

    Retain the returned handle for the caller's entire build. The lock file
    contains no payload and may remain; ownership is the open file lock.
    """
    handle = (tree / '.qualification-build.lock').open('a+')
    try:
        fcntl.flock(handle.fileno(), fcntl.LOCK_EX | fcntl.LOCK_NB)
    except BlockingIOError:
        handle.close()
        raise RuntimeError(f'qualification build tree is already in use: {tree}') from None
    return handle


def optimization_override(level):
    value = level if level.isdecimal() else json.dumps(level)
    return f'profile.release.package.nxrs-footprint-demo.opt-level={value}'


def selected_helpers(app, invocation_names):
    """Select the cycle helper and only helpers staged for this invocation."""
    names = ['esp32s3_cycles.c', *invocation_names]
    if any(not (app / name).is_file() for name in names):
        raise ValueError('prepared base or requested C helper is missing')
    return names


def capture_native_context(tree, variables, out, env):
    """Use the shared Make capture with the final application's exact flags."""
    tool = ROOT / 'target/debug/nxrs-build'
    if not tool.is_file():
        raise ValueError('build the host tool with cargo +1.100.0 build -p nxrs-build first')
    request = dict(action='native-context', data={}, root=str(ROOT), out=str(tree),
                   app=str(tree / 'apps/examples/nxrs_std_app'), target=TARGET,
                   make_args=list(variables))
    result = subprocess.run([str(tool), '--workspace-root', str(ROOT), 'inspect-profile'],
                            input=json.dumps(request), env=env, text=True,
                            capture_output=True)
    if result.returncode:
        raise ValueError(result.stderr.strip())
    captured = tree / 'native-context.json'
    if not captured.is_file():
        raise ValueError('native Make capture did not produce native-context.json')
    return freeze_native_context(captured, out)


def freeze_native_context(source, out):
    """Keep the measured compiler input with each standalone Rust bundle."""
    context = json.loads(source.read_text())
    if context.get('schema') != 1 or context.get('target') != TARGET:
        raise ValueError('native context must be captured from the prepared ESP32-S3 tree')
    for field in ('cc', 'ar', 'cflags'):
        words = context.get(field)
        if not isinstance(words, list) or not words or any(not isinstance(word, str) for word in words):
            raise ValueError(f'native context has no measured {field}')
    for field in ('config_sha256', 'effective_config_sha256', 'headers_sha256'):
        if not re.fullmatch(r'[0-9a-f]{64}', context.get(field, '')):
            raise ValueError(f'native context has no measured {field}')
    for field in ('directory', 'include'):
        path = Path(context.get(field, ''))
        if not path.is_absolute() or not path.is_dir():
            raise ValueError('native context requires the same accessible prepared tree; recapture it on this host')
    include = Path(context['include'])
    config = include.parent / '.config'
    if digest(config) != context['effective_config_sha256'] or \
            digest(include / 'nuttx/config.h') != context['config_sha256']:
        raise ValueError('native context configuration changed; recapture it from the prepared tree')
    options = config.read_text().splitlines()
    if 'CONFIG_LIBM_TOOLCHAIN=y' not in options or any(
            'CONFIG_' + option + '=y' in options
            for option in ('LIBM', 'LIBM_NEWLIB', 'LIBM_LIBMCS', 'LIBM_OPENLIBM', 'LIBM_NONE')):
        raise ValueError('prepared Xtensa tree must select CONFIG_LIBM_TOOLCHAIN=y for both C and Rust; rebuild the kernel first')
    destination = out / 'native-context.json'
    if source.resolve() != destination.resolve():
        shutil.copy2(source, destination)
    return destination


def fresh_link_arguments(context, out):
    """Relink only this app; Cargo does not track linker environment inputs."""
    identity = hashlib.sha256(context.read_bytes() + str(out.resolve()).encode()).hexdigest()
    return ['-C', 'metadata=' + identity]


def validate_platform_link(out, context):
    """Reject cached or changed partial links without fresh provider evidence."""
    path = out / 'rust-link.json'
    if not path.is_file():
        raise ValueError('fresh platform math link report required; rebuild the Rust input')
    report = json.loads(path.read_text())
    if report.get('platform_math', {}).get('native_context_sha256') != digest(context):
        raise ValueError('Rust link used a different native compiler context')
    if report.get('output_sha256') != digest(out / 'rust-input.elf'):
        raise ValueError('Rust link output changed')
    if report.get('partial_map_sha256') != digest(out / 'rust-partial.map'):
        raise ValueError('Rust partial map changed')
    for name in ('runtime', 'libm'):
        provider = report['platform_math'].get(name, {})
        archive = Path(provider.get('path', ''))
        if not archive.is_file() or provider.get('sha256') != digest(archive):
            raise ValueError(f'selected platform {name} changed or is unavailable on this host')
    return dict(native_context_sha256=digest(context), rust_link_sha256=digest(path))


def validate_bundle_math(bundle, proof, context):
    """Final links must consume the exact captured tree, flags and libraries."""
    expected = proof.get('native_context_sha256')
    saved = bundle / 'native-context.json'
    if not saved.is_file() or digest(saved) != expected or digest(context) != expected:
        raise ValueError('Rust/final native context differs; recapture and rebuild on this prepared tree')
    current = validate_platform_link(bundle, saved)
    if current['rust_link_sha256'] != proof.get('rust_link_sha256'):
        raise ValueError('Rust platform math link report changed')


def freeze_partial(messages, binary_name, partial):
    """Save a verified Cargo cache hit, without assuming an executable path."""
    if partial.is_file():
        return False
    binaries = [m for m in messages if m.get('reason') == 'compiler-artifact'
                and m['target']['name'] == binary_name and m.get('executable')]
    if len(binaries) != 1:
        raise ValueError('Cargo did not identify exactly one diagnostic executable')
    executable = Path(binaries[0]['executable']).resolve()
    header = subprocess.check_output(['xtensa-esp32s3-elf-readelf', '-h', str(executable)], text=True)
    if not re.search(r'Type:\s+REL\b', header) or 'Xtensa' not in header:
        raise ValueError('cached Cargo artifact is not a relocatable Xtensa input')
    shutil.copy2(executable, partial)
    return True


def refresh_registration(tree, make_variables, env, log):
    """Regenerate builtins when switching diagnostic command names.

    Incremental application links do not remove a previous PROGNAME's registry
    entry. Use NuttX's own generated-file targets, then register every selected
    application again. Kernel sources and configuration are left untouched.
    """
    common = ['make', f'TOPDIR={tree / "nuttx"}',
              f'APPDIR={tree / "apps"}', *make_variables]
    subprocess.run([*common, '-C', str(tree / 'apps/builtin'),
                    'clean_context'], env=env, stdout=log,
                   stderr=subprocess.STDOUT, check=True)
    # Application.mk's clean removes the shared libapps.a, so clean *all*
    # selected app .built stamps too; otherwise the archive can contain only
    # rebuilt builtins and lose NSH/the diagnostic entry.
    subprocess.run([*common, '-C', str(tree / 'apps'), 'clean'],
                   env=env, stdout=log, stderr=subprocess.STDOUT, check=True)
    subprocess.run([*common, '-C', str(tree / 'apps'), 'context'],
                   env=env, stdout=log, stderr=subprocess.STDOUT, check=True)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--tree', required=True, type=Path)
    parser.add_argument('--sysroot', required=True, type=Path)
    parser.add_argument('--cargo-target', type=Path,
                        default=Path(__file__).resolve().parents[2] / 'target/service-footprint/cargo')
    parser.add_argument('--out', required=True, type=Path)
    parser.add_argument('--case', default='payload', choices=('payload', 'rust-owned-z', 'rust-borrowed-z', 'rust-borrowed-2', 'rust-packet-wire-2', 'rust-packet-2', 'rust-packet-inplace-2', 'paired-wire', 'paired-packet', 'paired-packet-inplace'))
    parser.add_argument('--probe', action='store_true')
    parser.add_argument('--target-c-source', action='append', default=[], type=Path)
    parser.add_argument('--target-c-header', action='append', default=[], type=Path)
    parser.add_argument('--app-opt-level', choices=('z', 's', '2', '3'), default='z',
                        help='application-only optimization; pinned std remains size-built')
    parser.add_argument('--c-opt-level', choices=('s', '2'),
                        help='application-helper override; leave kernel optimization unchanged')
    parser.add_argument('--c-define', action='append', default=[],
                        help='safe NAME or NAME=decimal app-helper preprocessor define')
    parser.add_argument('--bin', default='cq-scale',
                        choices=('cq-scale', 'cq-payload-processing', 'event-services'))
    parser.add_argument('--command', default='cq_scale')
    args = parser.parse_args()
    if not re.fullmatch(r'[a-z][a-z0-9_]*', args.command):
        parser.error('invalid NuttX command name')
    for definition in args.c_define:
        if not re.fullmatch(r'[A-Z][A-Z0-9_]*(?:=[0-9]+)?', definition):
            parser.error(f'invalid C definition: {definition}')
    root = Path(__file__).resolve().parents[2]
    tree, sysroot, target, out = (p.resolve() for p in
                                (args.tree, args.sysroot, args.cargo_target, args.out))
    build_lock = lock_build_tree(tree)
    # Never overwrite prior evidence or clean/delete a user tree.
    out.mkdir(parents=True, exist_ok=False)
    config = tree / 'nuttx/.config'
    config_text = config.read_text()
    if 'CONFIG_EXAMPLES_NXRS_STD_APP=y\n' not in config_text or \
            'CONFIG_EXAMPLES_NXRS_BENCH=y\n' in config_text:
        parser.error('prepared tree must select the Rust app exclusively')
    before = digest(config)
    app = tree / 'apps/examples/nxrs_std_app'
    for header in args.target_c_header:
        if header.suffix != '.h' or not header.is_file():
            parser.error(f'missing C header: {header}')
        shutil.copy2(header.resolve(), app / header.name)
    base_source = Path(__file__).resolve().parent / 'esp32s3_cycles.c'
    if not base_source.is_file():
        parser.error(f'missing base C helper: {base_source}')
    shutil.copy2(base_source, app / base_source.name)
    staged_names = []
    for index, source in enumerate(args.target_c_source):
        name = 'nxrs_target_helper.c' if index == 0 else f'nxrs_target_helper_{index}.c'
        if not source.is_file() or source.suffix != '.c':
            parser.error(f'missing C helper: {source}')
        shutil.copy2(source.resolve(), app / name)
        staged_names.append(name)
    helpers = selected_helpers(app, staged_names)
    partial = out / 'rust-input.elf'
    make = ['make', '-j2', 'CROSSDEV=xtensa-esp32s3-elf-',
            f'NXRS_STD_ELF={partial}', f'NXRS_APP_COMMAND={args.command}',
            'NXRS_APP_PRIORITY=100', 'NXRS_APP_STACKSIZE=8192',
            'NXRS_TARGET_C_SOURCE=' + ' '.join(helpers),
            'NXRS_TARGET_C_FLAGS=' + ' '.join('-D' + definition for definition in args.c_define)
            + (f' -O{args.c_opt_level}' if args.c_opt_level else ''),
            'ESPTOOL_BINDIR=.']
    env = dict(os.environ)
    native_context = capture_native_context(tree, make[2:], out, env)
    env.update(RUSTUP_TOOLCHAIN='1.100.0', RUSTC_BOOTSTRAP='1',
               RUSTC=str(sysroot / 'bin/rustc'),
               RUSTDOC=str(sysroot / 'bin/rustdoc'),
               NUTTX_STD_SYSROOT=str(sysroot), CARGO_TARGET_DIR=str(target),
               NUTTX_STD_GNU_LINKER=shutil.which('xtensa-esp32s3-elf-ld'),
               NUTTX_STD_LINK_LOG=str(out / 'rust-link.json'),
               NXRS_NUTTX_NATIVE_CONFIG=str(native_context),
               CARGO_PROFILE_RELEASE_LTO='fat', CARGO_PROFILE_RELEASE_DEBUG='0',
               CARGO_PROFILE_RELEASE_STRIP='none',
               RUSTFLAGS=f'-C panic=immediate-abort -Zunstable-options -C linker={root}/tests/nuttx-std/link.py')
    if env['NUTTX_STD_GNU_LINKER'] is None:
        raise SystemExit('source the pinned ESP environment first')
    cargo = subprocess.check_output(['rustup', 'which', '--toolchain', '1.100.0', 'cargo'],
                                    text=True).strip()
    features = ['probe'] if args.probe else []
    env['NXRS_FOOTPRINT_CASE'] = args.case
    command = [cargo, '--config', 'build.jobs=2', '--config',
               optimization_override(args.app_opt_level),
               'rustc', '--locked', '--release',
               '-p', 'nxrs-footprint-demo',
               '--features', ','.join(features), '--bin', args.bin,
               '--target', str(tree / 'xtensa-esp32s3-nuttx.json'),
               '-Zbuild-std=std,panic_abort', '-Zjson-target-spec',
               '-Zbuild-std-features=backtrace-trace-only,optimize_for_size',
               '--message-format=json-render-diagnostics',
               '--', *fresh_link_arguments(native_context, out)]
    print('Cargo:', ','.join(features), flush=True)
    with (out / 'cargo-messages.jsonl').open('w') as log:
        subprocess.run(command, cwd=root, env=env, stdout=log, check=True)
    messages = [json.loads(line) for line in (out / 'cargo-messages.jsonl').read_text().splitlines()]
    std = [message for message in messages if message.get('reason') == 'compiler-artifact'
           and message['target']['name'] == 'std'
           and 'rlib' in message['target']['crate_types']]
    assert len(std) == 1, 'expected exactly one built std artifact'
    actual = Path(std[0]['target']['src_path']).resolve()
    expected = sysroot / 'lib/rustlib/src/rust/library/std/src/lib.rs'
    assert actual == expected.resolve(), 'Cargo selected a different std source'
    std_proof = dict(std_source=str(actual), selected_source_matches=True)
    (out / 'std-source.json').write_text(json.dumps(std_proof, indent=2) + '\n')
    # Freeze the executable identified by this successful Cargo build, even on
    # a cache hit. Validate that it is our relocatable partial link, not a host
    # or final executable. Never infer a cached path from a previous experiment.
    cached = freeze_partial(messages, args.bin, partial)
    math_input = validate_platform_link(out, native_context)
    binaries = [m for m in messages if m.get('reason') == 'compiler-artifact'
                and m['target']['name'] == args.bin and m.get('executable')]
    assert len(binaries) == 1 and binaries[0]['profile']['opt_level'] == args.app_opt_level, \
        'Cargo selected a different application optimization level'
    print('Relinking final NuttX image', flush=True)
    with (out / 'make.log').open('w') as log:
        refresh_registration(tree, make[2:], env, log)
        subprocess.run(make, cwd=tree / 'nuttx', env=env, stdout=log,
                       stderr=subprocess.STDOUT, check=True)
    assert digest(config) == before, 'NuttX config changed during relink'
    capture_native_context(tree, make[2:], out, env)
    validate_bundle_math(out, math_input, native_context)
    artifacts = {'nuttx': 'rust.elf', 'nuttx.map': 'rust-final.map',
                 'System.map': 'rust-system.map', 'nuttx.bin': 'rust.unpadded.bin',
                 'nuttx.merged.bin': 'rust.merged.bin', '.config': 'resolved.config'}
    for source, destination in artifacts.items():
        shutil.copy2(tree / 'nuttx' / source, out / destination)
    manifest = dict(tree=str(tree), sysroot=str(sysroot), features=features,
                    experiment_case=args.case,
                    app_opt_level=args.app_opt_level, cargo_artifact_cached=cached,
                    rust_source_sha256=digest(Path(__file__).resolve().parent / 'src' /
                                             {'cq-scale': 'scale.rs',
                                              'cq-payload-processing': 'payload_processing.rs',
                                              'event-services': '../../event-services-comparison/nuttx.rs'}[args.bin]),
                    build_script_sha256=digest(Path(__file__).resolve().parent / 'build.rs'),
                    rust_module_sha256={p.name: digest(p) for p in
                                        (Path(__file__).resolve().parent / 'src').glob('*.rs')},
                    config_sha256=before, cargo_command=command, make_command=make,
                    helper_sha256={name: digest(app / name) for name in helpers},
                    header_sha256={header.name: digest(app / header.name)
                                   for header in args.target_c_header},
                    std_source=std_proof, **math_input,
                    artifacts={name: digest(out / name) for name in artifacts.values()})
    (out / 'relink-provenance.json').write_text(json.dumps(manifest, indent=2) + '\n')
    print('Saved:', out, flush=True)


if __name__ == '__main__':
    main()
