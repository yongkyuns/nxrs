#!/usr/bin/env python3
"""Build the guide's source project and execute each revision on NuttX/QEMU."""
from __future__ import annotations

import hashlib
import json
import os
from pathlib import Path
import platform
import pty
import re
import select
import shlex
import shutil
import signal
import subprocess
import sys
import tempfile
import time

from check_examples import (BLINKY_BUILD_DIR, ROOT, command, create_blinky_project,
                            create_project, environment, install_frontend, phases, run, run_blinky_host,
                            validate_blinky_output)

sys.path.insert(0, str(ROOT / 'tests'))
from rtos_harness.nuttx import verify_identity

BUILD_DIR = Path('target/build/hello-esp32s3_qemu_mock')
REPORT = ROOT / 'target/first-firmware'


def digest(path: Path) -> str:
    with path.open('rb') as stream:
        return hashlib.file_digest(stream, 'sha256').hexdigest()


def validate_response(text: str, sent: str, expected: str) -> None:
    """Only complete output lines count; command echo is not application output."""
    lines = [line.strip() for line in text.replace('\r', '').splitlines()]
    lines = [line for line in lines if line]
    if not lines or lines[-1] != 'nsh>':
        raise ValueError('missing shell prompt after command')
    lines.pop()
    # NSH readline prefixes its command echo with VT100 clear-to-end-of-line.
    # Accept only that exact echo; keep application output and raw logs intact.
    if lines and lines[0] in (sent, '\x1b[K' + sent):
        lines.pop(0)
    if sent == 'blinky':
        validate_blinky_output('\n'.join(lines), expected)
    elif sent == 'timer_smp':
        match = re.fullmatch(re.escape(expected) + r' callbacks=([1-9][0-9]*) mismatches=0 wrong_cpu=0',
                             '\n'.join(lines))
        if not match or not 2 < int(match[1]) <= 20000:
            raise ValueError(f'timer SMP qualification failed: {lines!r}')
    elif lines != expected.splitlines():
        raise ValueError(f'{sent!r}: expected {expected.splitlines()!r}, got {lines!r}')


def stop_process(process: subprocess.Popen) -> None:
    """Reap the owned process and stop its process group on every exit path."""
    try:
        os.killpg(process.pid, signal.SIGTERM)
    except ProcessLookupError:
        pass
    try:
        process.wait(timeout=5)
    except subprocess.TimeoutExpired:
        os.killpg(process.pid, signal.SIGKILL)
        process.wait(timeout=5)


class Console:
    def __init__(self, args: list[str], log: Path, *, limit: int = 128 * 1024):
        self.log = log
        self.limit = limit
        self.raw = bytearray()
        self.pending = ''
        self.closed = False
        self.fd, slave = pty.openpty()
        try:
            self.process = subprocess.Popen(args, stdin=slave, stdout=slave,
                                            stderr=slave, start_new_session=True)
        except BaseException:
            os.close(self.fd)
            raise
        finally:
            os.close(slave)

    def until(self, marker: str, seconds: float) -> str:
        deadline = time.monotonic() + seconds
        while marker not in self.pending:
            remaining = deadline - time.monotonic()
            if remaining <= 0:
                raise TimeoutError(f'console deadline waiting for {marker!r}')
            if select.select([self.fd], [], [], min(remaining, 0.1))[0]:
                try:
                    data = os.read(self.fd, 8192)
                except OSError as error:
                    raise RuntimeError('console closed before the expected response') from error
                if not data:
                    raise RuntimeError('console EOF')
                if len(self.raw) + len(data) > self.limit:
                    self.raw.extend(data[:max(0, self.limit - len(self.raw))])
                    raise RuntimeError('console transcript limit exceeded')
                self.raw.extend(data)
                self.pending += data.decode('utf-8', errors='replace').replace('\r', '')
            elif self.process.poll() is not None:
                raise RuntimeError(f'emulator exited early: {self.process.returncode}')
        end = self.pending.index(marker) + len(marker)
        answer, self.pending = self.pending[:end], self.pending[end:]
        return answer

    def shell(self, value: str) -> str:
        if '\n' in value or '\r' in value:
            raise ValueError('shell requests must be single commands')
        os.write(self.fd, (value + '\n').encode())
        return self.until('nsh>', 20)

    def close(self) -> None:
        if self.closed:
            return
        self.closed = True
        try:
            stop_process(self.process)
        finally:
            os.close(self.fd)
            self.log.parent.mkdir(parents=True, exist_ok=True)
            self.log.write_bytes(self.raw)


def task_ids(response: str) -> set[int]:
    return {int(fields[0]) for line in response.splitlines()
            if (fields := line.split()) and fields[0].isdigit()}


def boot(qemu: Path, image: Path, expected: str, log: Path, *, app_command: str = 'hello') -> dict:
    before = digest(image)
    # Same machine/flash/no-network/snapshot options as the interactive guide.
    # A separate stdio console replaces -nographic's interactive monitor mux.
    args = [str(qemu.resolve()), '-display', 'none', '-serial', 'stdio',
            '-monitor', 'none', '-machine', 'esp32s3', '-nic', 'none',
            '-no-reboot', '-snapshot',
            '-drive', f'file={image.resolve()},if=mtd,format=raw']
    console = Console(args, log)
    try:
        console.until('nsh>', 60)
        verify_identity(console.shell)
        if app_command in ('blinky', 'timer_smp'):
            tasks = console.shell('ps')
            baseline = task_ids(tasks)
            workers = [line for line in tasks.splitlines() if re.search(r'\blpwork\b', line)]
            if not baseline or len(workers) != 1:
                raise RuntimeError('Timer qualification requires one shared LPWORK callback worker')
        for _ in range(2):
            validate_response(console.shell(app_command), app_command, expected)
            validate_response(console.shell('echo $?'), 'echo $?', '0')
        if app_command in ('blinky', 'timer_smp') and task_ids(console.shell('ps')) != baseline:
            raise RuntimeError('Timer qualification did not restore the baseline task list')
        if re.search(rb'panic|assertion failed|guru meditation', console.raw, re.I):
            raise RuntimeError('guest reported a fatal error')
        if console.process.poll() is not None:
            raise RuntimeError('emulator exited before test cleanup')
    finally:
        console.close()
    if digest(image) != before:
        raise RuntimeError('QEMU changed the build image despite snapshot mode')
    return {'command': args, 'image_sha256': before, 'invocations': 2, 'application': app_command,
            'expected_output': expected, 'exit_status': 0, 'uname': 'NuttX',
            'console_log': str(log.relative_to(ROOT)), 'result': 'passed'}


def build(args: list[str], env: dict[str, str], log: Path, *,
          expected_image: Path, cwd: Path = ROOT) -> None:
    print('$ ' + shlex.join(args), flush=True)
    with log.open('w') as stream:
        process = subprocess.Popen(args, cwd=cwd, env=env, stdout=stream,
                                   stderr=subprocess.STDOUT, start_new_session=True)
        try:
            status = process.wait(timeout=1200)
        finally:
            if process.poll() is None:
                stop_process(process)
    if status != 0:
        print(log.read_text(errors='replace')[-16000:], flush=True)
        raise subprocess.CalledProcessError(status, args)
    if not expected_image.is_file():
        raise FileNotFoundError(f'build did not produce {expected_image}')


def main() -> None:
    if platform.system() != 'Linux' or platform.machine() != 'x86_64':
        raise SystemExit('the first-firmware target test requires Linux x86_64')
    env = environment()
    qemu_name = run(['bash', '-c', 'source "$1"; command -v qemu-system-xtensa',
                     'tutorial-qemu', str(ROOT / 'target/qemu-tools/environment.sh')], ROOT, env).strip()
    qemu = Path(qemu_name)
    if not qemu.is_file():
        raise FileNotFoundError('install the pinned QEMU tools first')
    REPORT.mkdir(parents=True, exist_ok=True)
    result_path = REPORT / 'report.json'
    result_path.unlink(missing_ok=True)
    report = {'result': 'failed', 'toolchain': env['RUSTUP_TOOLCHAIN'], 'phases': []}
    previous_image = None
    try:
        with tempfile.TemporaryDirectory(prefix='nxrs-first-firmware-') as directory:
            env = install_frontend(Path(directory) / 'install', env)
            project = Path(directory) / 'hello'
            output_dir = project / BUILD_DIR
            image = output_dir / 'nuttx/nuttx.merged.bin'
            create_project(project, env)
            report['application_manifest'] = str(project / 'Cargo.toml')
            report['manifest_sha256'] = digest(project / 'Cargo.toml')
            for name, source, expected in phases():
                (project / 'src/main.rs').write_text(source)
                (REPORT / f'{name}.rs').write_text(source)
                output = run(command('getting-started.md', 'host', project), project, env)
                if output.strip() != expected:
                    raise RuntimeError(f'{name}: unexpected host output')
                args = command('firmware.md', 'build', project)
                # Keep normal incremental state, as in the documented workflow.
                # Successful output and the changed image must match this source.
                build(args, env, REPORT / f'{name}-build.log', expected_image=image, cwd=project)
                # Retain the existing build records before the temporary
                # application (including its target directory) is removed.
                for pattern in ('*.json', '*.config'):
                    for record in output_dir.glob(pattern):
                        shutil.copy2(record, REPORT / record.name)
                image_hash = digest(image)
                if image_hash == previous_image:
                    raise RuntimeError(f'{name}: changed source produced the previous image')
                row = boot(qemu, image, expected, REPORT / f'{name}-console.log')
                row.update(phase=name, source_sha256=digest(project / 'src/main.rs'),
                           build_command=args, host_output=output.strip())
                report['phases'].append(row)
                previous_image = image_hash
                print(f'TUTORIAL_PHASE PASS phase={name} image_sha256={image_hash}', flush=True)
            blinky = Path(directory) / 'blinky-workspace/app/blinky'
            create_blinky_project(blinky, env)
            expected = run_blinky_host(blinky, env)
            output_dir = blinky / BLINKY_BUILD_DIR
            image = output_dir / 'nuttx/nuttx.merged.bin'
            blinky_report = REPORT / 'blinky'
            blinky_report.mkdir(exist_ok=True)
            args = command('blinky.md', 'blinky-build', blinky)
            build(args, env, blinky_report / 'build.log', expected_image=image, cwd=blinky)
            for pattern in ('*.json', '*.config'):
                for record in output_dir.glob(pattern):
                    shutil.copy2(record, blinky_report / record.name)
            row = boot(qemu, image, expected, blinky_report / 'console.log', app_command='blinky')
            row.update(build_command=args, source_sha256=digest(blinky / 'src/main.rs'),
                       manifest_sha256=digest(blinky / 'Cargo.toml'), host_output=expected)
            report['blinky'] = row
            print('TUTORIAL_PHASE PASS phase=blinky', flush=True)
            # Qualify the same timer HAL on both CPUs, including cancellation
            # while LPWORK executes a callback and repeated notifications.
            fixture = ROOT / 'tests/nuttx-std/timer-smp'
            smp_report = REPORT / 'timer-smp'
            smp_report.mkdir(exist_ok=True)
            smp_out = Path(directory) / 'timer-smp-build'
            smp_image = smp_out / 'nuttx/nuttx.merged.bin'
            args = ['cargo', 'nxrs', 'build', '--manifest-path', str(fixture / 'Cargo.toml'),
                    '--target', 'wroom_timer_smp', '--target-c-source',
                    str(fixture / 'affinity.c'), '--out', str(smp_out)]
            build(args, env, smp_report / 'build.log', expected_image=smp_image)
            for pattern in ('*.json', '*.config'):
                for record in smp_out.glob(pattern):
                    shutil.copy2(record, smp_report / record.name)
            expected = 'TIMER_SMP PASS rounds=16 owner=0 callback=1 notifications=20000'
            row = boot(qemu, smp_image, expected, smp_report / 'console.log',
                       app_command='timer_smp')
            row.update(build_command=args, source_sha256=digest(fixture / 'src/main.rs'))
            report['timer_smp'] = row
            print('TIMER_SMP PASS', flush=True)
        report['result'] = 'passed'
    except BaseException as error:
        report['error'] = f'{type(error).__name__}: {error}'
        raise
    finally:
        result_path.write_text(json.dumps(report, indent=2) + '\n')
    print('FIRST_FIRMWARE PASS phases=3 blinky=passed target_invocations=8', flush=True)


if __name__ == '__main__':
    main()
