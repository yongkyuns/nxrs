#!/usr/bin/env python3
"""Create and compile the guide's source project, without copying build outputs."""
from __future__ import annotations

import json
import os
from pathlib import Path
import re
import shlex
import shutil
import subprocess
import tempfile
import tomllib

ROOT = Path(__file__).resolve().parents[2]
GUIDE = ROOT / 'website/guide'
BLINKY_BUILD_DIR = Path('target/build/blinky-wroom_blinky')


def block(page: str, tag: str, language: str) -> str:
    text = (GUIDE / page).read_text()
    pattern = rf'<!-- tutorial:{re.escape(tag)} -->\s*```{re.escape(language)}\n(.*?)\n```'
    found = re.findall(pattern, text, re.S)
    if len(found) != 1:
        raise ValueError(f'{page}: expected exactly one tutorial:{tag} {language} block')
    return found[0] + '\n'


def command(page: str, tag: str, project: Path) -> list[str]:
    return [str(project.resolve()) if part in (f'../{project.name}', f'app/{project.name}') else part
            for part in shlex.split(block(page, tag, 'sh'))]


def environment() -> dict[str, str]:
    env = os.environ.copy()
    env['RUSTUP_TOOLCHAIN'] = tomllib.loads((ROOT / 'rust-toolchain.toml').read_text())['toolchain']['channel']
    for name in ('NXRS_PLATFORM', 'RUSTC', 'RUSTDOC', 'CARGO_BUILD_TARGET',
                 'CARGO_TARGET_DIR', 'RUSTFLAGS', 'CARGO_ENCODED_RUSTFLAGS', 'NXRS_SDK_ROOT',
                 'NXRS_RESOLVED_PROFILE'):
        env.pop(name, None)
    return env


def run(args: list[str], cwd: Path, env: dict[str, str], *, timeout: int = 180) -> str:
    print('$ ' + shlex.join(args), flush=True)
    result = subprocess.run(args, cwd=cwd, env=env, text=True,
                            stdout=subprocess.PIPE, stderr=subprocess.PIPE, timeout=timeout)
    print(result.stdout, end='', flush=True)
    print(result.stderr, end='', flush=True)
    result.check_returncode()
    return result.stdout


def install_frontend(directory: Path, env: dict[str, str]) -> dict[str, str]:
    # Exercise Cargo's installed-subcommand path. Reuse the checkout's debug
    # artifacts in CI rather than compiling a second optimized host frontend.
    args = shlex.split(block('getting-started.md', 'install', 'sh'))
    run(args + ['--debug', '--target-dir', str(ROOT / 'target'), '--root', str(directory)],
        ROOT, env, timeout=600)
    return dict(env, PATH=str(directory / 'bin') + os.pathsep + env['PATH'])


def create_project(project: Path, env: dict[str, str]) -> None:
    if project.exists():
        raise FileExistsError(f'refusing to overwrite {project}')
    run(command('getting-started.md', 'create', project), ROOT, env)
    (project / 'src/main.rs').write_text(block('getting-started.md', 'source', 'rust'))


def blinky_sources() -> tuple[str, str]:
    manifest = block('blinky.md', 'blinky-manifest', 'toml')
    source = block('blinky.md', 'blinky-source', 'rust')
    reference = ROOT / 'website/examples/blinky'
    checked = tomllib.loads((reference / 'Cargo.toml').read_text())
    published = tomllib.loads(manifest)
    sdk = tomllib.loads((ROOT / 'Cargo.toml').read_text())
    if not any(ROOT / 'hal/led' in ROOT.glob(pattern) for pattern in sdk['workspace']['members']):
        raise ValueError('LED must be a workspace member')
    reference_workspace = checked.pop('workspace')
    if reference_workspace['package'] != sdk['workspace']['package']:
        raise ValueError('Blinky reference differs from the SDK package defaults')
    for name, dependency in published['dependencies'].items():
        if isinstance(dependency, dict) and 'path' in dependency:
            reference_dependency = checked['dependencies'][name]
            if (ROOT / 'app/blinky' / dependency['path']).resolve() != (reference / reference_dependency['path']).resolve():
                raise ValueError(f'Blinky tutorial has the wrong {name} dependency')
            reference_dependency['path'] = dependency['path']
    minimal = block('blinky.md', 'blinky-minimal-source', 'rust')
    if minimal != (reference / 'examples/minimal.rs').read_text():
        raise ValueError('Blinky minimal tutorial differs from the checked-in application')
    executable = (reference / 'src/main.rs').read_text().split('#[cfg(test)]', 1)[0].rstrip() + '\n'
    if checked != published or source != executable:
        raise ValueError('Blinky tutorial differs from the checked-in application')
    return manifest, source


def create_blinky_project(project: Path, env: dict[str, str]) -> None:
    if project.exists():
        raise FileExistsError(f'refusing to overwrite {project}')
    manifest, source = blinky_sources()
    # Copy the dependencies needed by this source example, including their local build inputs.
    workspace = project.parents[1]
    workspace.mkdir(parents=True)
    defaults = tomllib.loads((ROOT / 'Cargo.toml').read_text())['workspace']['package']
    members = ('hal/led', 'shared/messaging', 'service/logging', 'shared/text', 'os',
               'tools/build-support', 'tools/protobuf-codegen', 'tests/allocation-probe', 'shared/acquisition')
    for member in members:
        shutil.copytree(ROOT / member, workspace / member,
                        ignore=shutil.ignore_patterns("target", ".git"))
    workspace_manifest = workspace / 'Cargo.toml'
    workspace_manifest.write_text(
        '[workspace]\nmembers = ["app/*", "hal/*", "shared/*", "service/*", "os", "tools/*", "tests/allocation-probe"]\nresolver = "2"\n\n[workspace.package]\n'
        f'edition = {json.dumps(defaults["edition"])}\nversion = {json.dumps(defaults["version"])}\n')
    original_workspace = workspace_manifest.read_bytes()
    run(shlex.split(block('blinky.md', 'blinky-create', 'sh')), workspace, env)
    run(command('blinky.md', 'blinky-add-led', project), project, env)
    (project / 'src/main.rs').write_text(block('blinky.md', 'blinky-minimal-source', 'rust'))
    host = command('blinky.md', 'blinky-host', project)
    output = run(host[1:], project, dict(env, NXRS_PLATFORM='mock', NXRS_SDK_ROOT=str(ROOT)))
    if output.strip() != block('blinky.md', 'blinky-minimal-output', 'text').strip():
        raise ValueError(f'Blinky minimal: unexpected output {output!r}')
    run(command('blinky.md', 'blinky-add', project), project, env)
    if workspace_manifest.read_bytes() != original_workspace:
        raise ValueError('Cargo did not discover Blinky through the workspace glob')
    manifest_path = project / 'Cargo.toml'
    generated = tomllib.loads(manifest_path.read_text())
    # Cargo adds a version requirement even for local workspace members.
    for dependency in generated['dependencies'].values():
        if isinstance(dependency, dict) and 'path' in dependency:
            if dependency.pop('version', None) not in (None, defaults['version']):
                raise ValueError('Blinky workspace dependency version differs')
    if generated != tomllib.loads(manifest):
        raise ValueError('cargo add did not generate the documented Blinky dependency')
    manifest_path.write_text(manifest)
    (project / 'src/main.rs').write_text(source)


def validate_blinky_output(output: str, expected: str) -> None:
    timer = '[INFO blinky] Timer'
    lines = output.strip().splitlines()
    transitions = [i for i, line in enumerate(lines) if line != timer]
    if ([lines[i] for i in transitions] != [line for line in expected.splitlines() if line != timer]
            or lines.count(timer) != expected.splitlines().count(timer)
            or not any(line == timer for line in lines[transitions[0] + 1:transitions[-1]])):
        raise ValueError(f'Blinky: unexpected event output {lines!r}')


def run_blinky_host(project: Path, env: dict[str, str]) -> str:
    args = command('blinky.md', 'blinky-host', project)
    if args[0] != 'NXRS_PLATFORM=mock':
        raise ValueError('Blinky host command must select the mock LED')
    expected = block('blinky.md', 'blinky-output', 'text').strip()
    output = run(args[1:], project, dict(env, NXRS_PLATFORM='mock', NXRS_SDK_ROOT=str(ROOT))).strip()
    validate_blinky_output(output, expected)
    return output


def phases() -> list[tuple[str, str, str]]:
    return [
        ('hello', block('getting-started.md', 'source', 'rust'), 'Hello from NXRS'),
        ('edited', block('firmware.md', 'modified-source', 'rust'), 'Hello again from NXRS'),
        ('worker', block('worker.md', 'worker-source', 'rust'), 'Processed total: 6'),
    ]


def main() -> None:
    env = environment()
    report = {'toolchain': env['RUSTUP_TOOLCHAIN'], 'checks': []}
    with tempfile.TemporaryDirectory(prefix='nxrs-guide-') as directory:
        env = install_frontend(Path(directory) / 'install', env)
        report['checks'].append('installed Cargo subcommand')
        project = Path(directory) / 'hello'
        create_project(project, env)
        lockfile = project / 'Cargo.lock'
        original_lock = None
        for name, source, expected in phases():
            (project / 'src/main.rs').write_text(source)
            output = run(command('getting-started.md', 'host', project), project, env)
            if output.strip() != expected:
                raise RuntimeError(f'{name}: unexpected application output')
            if original_lock is None:
                original_lock = lockfile.read_bytes()
            elif lockfile.read_bytes() != original_lock:
                raise RuntimeError(f'{name}: unexpected lockfile change')
            report['checks'].append(f'cargo-new source project: {name} host execution')
        plan = json.loads(run(command('firmware.md', 'build', project) + ['--dry-run'], project, env))
        entry = plan['deployment']['resource-budgets']['registered-command']
        if (plan['bin'], plan['command'], entry['priority'], entry['stack-bytes']) != ('hello', 'hello', 100, 32768):
            raise RuntimeError('NuttX planner did not derive the vanilla Cargo entry defaults')
        if Path(plan['output']) != project.resolve() / 'target/build/hello-esp32s3_qemu_mock':
            raise RuntimeError('NuttX planner did not select the application-local build directory')
        report['checks'].append('external application accepted by NuttX build planner with default entry settings')
        blinky = Path(directory) / 'blinky-workspace/app/blinky'
        create_blinky_project(blinky, env)
        run_blinky_host(blinky, env)
        # No selected provider: compilation succeeds, and the typed HAL error
        # reaches main without requiring any extra package metadata.
        unsupported = subprocess.run(['cargo', 'run', '--quiet'], cwd=blinky, env=env,
                                     capture_output=True, text=True, timeout=180)
        if (unsupported.returncode != 1 or
                unsupported.stdout.strip() != '[ERROR blinky] Error: Unsupported'):
            raise RuntimeError(f'Blinky: expected Unsupported, got {unsupported}')
        plan = json.loads(run(['cargo', 'nxrs', 'build', '--target',
                               'esp32s3_qemu_mock', '--dry-run'], blinky, env))
        if any(provider['capability'] == 'led' for provider in plan['deployment']['providers']):
            raise RuntimeError('Blinky: expected an unbound LED profile')
        report['checks'].append('Blinky unbound profile is accepted and HAL returns Unsupported')
        for tag, profile in [('blinky-build', 'wroom-blinky'),
                             ('blinky-board', 'pico2w-blinky'),
                             ('blinky-cores3', 'm5stack-cores3-blinky')]:
            args = command('blinky.md', tag, blinky)
            args.append('--dry-run')
            plan = json.loads(run(args, blinky, env))
            selected = plan['bin'], plan['command'], plan['deployment']['platform']
            if selected != ('blinky', 'blinky', profile):
                raise RuntimeError(f'Blinky: unexpected build selection for {profile}')
            if tag == 'blinky-build' and Path(plan['output']) != blinky.resolve() / BLINKY_BUILD_DIR:
                raise RuntimeError('Blinky: build output differs from the illustrated QEMU path')
            for capability in ('led', 'timer'):
                if not any(p['capability'] == capability and p['implementation'] == 'nuttx'
                           for p in plan['deployment']['providers']):
                    raise RuntimeError(f'Blinky: {profile} must use the native {capability} provider')
        report['checks'].append('cargo-new Blinky minimal and concurrent host mock, QEMU and board profile selection')
        (blinky / 'src/main.rs').write_text((ROOT / 'website/examples/blinky/src/main.rs').read_text())
        run(['cargo', 'test', '--locked', '--offline'], blinky,
            dict(env, NXRS_PLATFORM='mock', NXRS_SDK_ROOT=str(ROOT)))
        report['checks'].append('Blinky native timer event and disconnection test')

    env = environment()
    run(['cargo', 'test', '--locked', '--offline', '--manifest-path',
         str(ROOT / 'website/examples/basic-firmware/Cargo.toml'), '--all-targets'], ROOT, env)
    report['checks'].append('source-matched worker lifecycle tests')
    output = run(['cargo', 'run', '--locked', '-p', 'std-demo', '--', '--list'], ROOT, env)
    if 'channels' not in output.splitlines() or 'deadlines' not in output.splitlines():
        raise RuntimeError('missing documented standard-library recipes')
    output = run(['cargo', 'run', '--locked', '-p', 'std-demo', '--', '--case', 'channels'], ROOT, env)
    if 'STD_DEMO PASS cases=1' not in output:
        raise RuntimeError('standard-library channel example did not complete')
    report['checks'].append('documented std-demo list and channel commands')
    report['result'] = 'passed'
    output_path = ROOT / 'target/website-examples.json'
    output_path.parent.mkdir(parents=True, exist_ok=True)
    output_path.write_text(json.dumps(report, indent=2) + '\n')
    print(json.dumps(report, indent=2))


if __name__ == '__main__':
    main()
