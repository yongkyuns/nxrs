#!/usr/bin/env python3
"""Exercise actual warm resets in one ESP32-S3 QEMU instance."""
import argparse
import os
from pathlib import Path
import re
import selectors
import subprocess
import time


CONTEXT = (
    rb"(\S+) detail=(\d+) cpu=(\d+) pid=(-?\d+) "
    rb"task=(\S+) pc=([0-9a-f]{8}) sp=([0-9a-f]{8}) source=([^\r\n]*)"
)
RECORD = re.compile(rb"Previous crash: " + CONTEXT)
HISTORY = re.compile(rb"Retained crash: " + CONTEXT)
RESET_REASON = re.compile(rb"ESP32-S3 reset reason: (\d+)")
FAULT_CASES = (
    ('oom', 1, b'allocation', 8 * 1024 * 1024),
    ('panic', 0, b'exception', 0),
    ('stack', 1, b'stack-margin', 256),
    ('abort', 0, b'abort', 0),
)


def check_record(result, case):
    name, cpu, kind, detail = case
    matches = RECORD.findall(result)
    reason = RESET_REASON.search(result)
    assert len(matches) == 1 and reason and int(reason[1]) == 3, result[-4000:]
    observed_kind, observed_detail, observed_cpu, pid, task, pc, sp, source = matches[0]
    assert (observed_kind, int(observed_detail), int(observed_cpu)) == (kind, detail, cpu), matches
    assert int(pid) > 0 and task.startswith(b'retained_crash'), matches
    assert int(pc, 16) != 0 and int(sp, 16) != 0, matches
    if name == 'stack':
        assert source.startswith(b'nxsched_checkstack'), matches
    print(f'PASS: {name} on CPU {cpu}: {matches[0]!r}', flush=True)
    return matches[0]


def exercise(qemu, image, output):
    # Single-threaded TCG preserves two guest cores while serializing emulator
    # reset events. Parallel TCG intermittently leaves the peer in old code.
    command = [qemu, '-machine', 'esp32s3', '-smp', '2', '-accel', 'tcg,thread=single',
               '-display', 'none',
               '-serial', 'stdio', '-monitor', 'none', '-nic', 'none', '-snapshot',
               '-drive', f'file={image.resolve()},if=mtd,format=raw']
    with output.open('wb') as log, subprocess.Popen(
            command, stdin=subprocess.PIPE, stdout=subprocess.PIPE,
            stderr=subprocess.STDOUT, bufsize=0) as proc, selectors.DefaultSelector() as sel:
        sel.register(proc.stdout, selectors.EVENT_READ)

        def prompt():
            transcript = bytearray()
            deadline = time.monotonic() + 45
            while time.monotonic() < deadline:
                if not sel.select(max(0, deadline - time.monotonic())):
                    break
                chunk = os.read(proc.stdout.fileno(), 4096)
                if not chunk:
                    break
                log.write(chunk)
                log.flush()
                transcript.extend(chunk)
                if b'nsh>' in transcript:
                    return bytes(transcript)
            raise AssertionError(f'no NuttShell prompt; tail={transcript[-2000:]!r}')

        def run(command):
            proc.stdin.write(command.encode() + b'\n')
            proc.stdin.flush()
            return prompt()

        try:
            boot = prompt()
            assert RESET_REASON.search(boot) and not RECORD.search(boot), boot[-2000:]
            normal = run('retained_crash fallible')
            assert b'Fallible allocation recovered' in normal and not RESET_REASON.search(normal), normal
            last = {}
            for case in FAULT_CASES:
                result = run(f'retained_crash {case[0]} {case[1]}')
                last[case[1]] = check_record(result, case)
                normal = run('retained_crash fallible')
                assert b'Fallible allocation recovered' in normal and not RECORD.search(normal), normal
            reset = run('reboot')
            reason = RESET_REASON.search(reset)
            assert reason and int(reason[1]) == 3 and not RECORD.search(reset), reset[-4000:]
            assert set(HISTORY.findall(reset)) == set(last.values()), reset[-4000:]
            print('PASS: ordinary software reset preserves history without a fresh crash', flush=True)
        finally:
            proc.terminate()
            try:
                proc.wait(timeout=5)
            except subprocess.TimeoutExpired:
                proc.kill()
                proc.wait()


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--image', type=Path, required=True)
    parser.add_argument('--output', type=Path, required=True)
    parser.add_argument('--qemu', default='qemu-system-xtensa')
    args = parser.parse_args()
    exercise(args.qemu, args.image, args.output)
