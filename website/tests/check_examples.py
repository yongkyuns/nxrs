#!/usr/bin/env python3
"""Create and compile the guide's source project, without copying build outputs."""
from __future__ import annotations

import json
import os
from pathlib import Path
import re
import shlex
import subprocess
import tempfile
import tomllib

ROOT = Path(__file__).resolve().parents[2]
GUIDE = ROOT / 'website/guide'


def block(page: str, tag: str, language: str) -> str:
    text = (GUIDE / page).read_text()
    pattern = rf'<!-- tutorial:{re.escape(tag)} -->\s*```{re.escape(language)}\n(.*?)\n```'
    found = re.findall(pattern, text, re.S)
    if len(found) != 1:
        raise ValueError(f'{page}: expected exactly one tutorial:{tag} {language} block')
    return found[0] + '\n'


def command(page: str, tag: str, project: Path) -> list[str]:
    return [part.replace('../hello', str(project.resolve()))
            for part in shlex.split(block(page, tag, 'sh'))]


def environment() -> dict[str, str]:
    env = os.environ.copy()
    env['RUSTUP_TOOLCHAIN'] = tomllib.loads((ROOT / 'rust-toolchain.toml').read_text())['toolchain']['channel']
    for name in ('NXRS_PLATFORM', 'RUSTC', 'RUSTDOC', 'CARGO_BUILD_TARGET',
                 'CARGO_TARGET_DIR', 'RUSTFLAGS', 'CARGO_ENCODED_RUSTFLAGS', 'NXRS_SDK_ROOT'):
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
    run(command('first-application.md', 'create', project), ROOT, env)
    (project / 'src/main.rs').write_text(block('first-application.md', 'source', 'rust'))


def phases() -> list[tuple[str, str, str]]:
    return [
        ('hello', block('first-application.md', 'source', 'rust'), 'Hello from NXRS'),
        ('edited', block('firmware.md', 'modified-source', 'rust'), 'Hello again from NXRS'),
        ('worker', block('services.md', 'worker-source', 'rust'), 'Processed total: 6'),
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
            output = run(command('first-application.md', 'host', project), project, env)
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

    env = environment()
    run(['cargo', 'test', '--locked', '--offline', '--manifest-path',
         str(ROOT / 'website/examples/basic-firmware/Cargo.toml'), '--all-targets'], ROOT, env)
    report['checks'].append('source-matched worker lifecycle tests')
    output = run(['cargo', 'run', '--locked', '-p', 'nxrs-std-demo', '--', '--list'], ROOT, env)
    if 'channels' not in output.splitlines() or 'deadlines' not in output.splitlines():
        raise RuntimeError('missing documented standard-library recipes')
    output = run(['cargo', 'run', '--locked', '-p', 'nxrs-std-demo', '--', '--case', 'channels'], ROOT, env)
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
