#!/usr/bin/env python3
"""Exercise native warm resets with full or compact retained records in QEMU."""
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
RESET_REASON = re.compile(rb"(?:ESP32-S3|RP2350) reset reason: (\d+)")
FAULT_CASES = (
    ('oom', 1, b'allocation', 8 * 1024 * 1024),
    ('panic', 0, b'exception', 0),
    ('stack', 1, b'stack-margin', 256),
    ('abort', 0, b'abort', 0),
)
READY_PROMPT = re.compile(rb"(?:\A|[\r\n])nsh> \x1b\[K\Z")


def read_output(sel, stream, log, deadline, complete, waiting_for):
    transcript = bytearray()
    while time.monotonic() < deadline:
        if not sel.select(max(0, deadline - time.monotonic())):
            break
        chunk = os.read(stream.fileno(), 4096)
        if not chunk:
            break
        log.write(chunk)
        log.flush()
        transcript.extend(chunk)
        if complete(transcript):
            return bytes(transcript)
    raise AssertionError(f'no {waiting_for}; tail={transcript[-2000:]!r}')


def read_prompt(sel, stream, log, deadline=None):
    # NSH prints the prompt before entering readline. Both fixtures use
    # READLINE_ECHO, so wait for its erase-to-end-of-line sequence too.
    if deadline is None:
        deadline = time.monotonic() + 45
    return read_output(sel, stream, log, deadline, READY_PROMPT.search, 'NuttShell prompt')


def send_command(proc, sel, log, command):
    # Pace the UART input by actual readline echoes. A host-speed burst can
    # overrun the simulated FIFO, especially just after warm reset. Submit
    # the command only once, after every character has been echoed exactly.
    deadline = time.monotonic() + 45
    echoed = bytearray()
    for byte in command.encode():
        character = bytes([byte])
        proc.stdin.write(character)
        proc.stdin.flush()
        actual = read_output(sel, proc.stdout, log, deadline, bool, 'command echo')
        assert actual == character, (character, actual)
        echoed.extend(actual)
    proc.stdin.write(b'\n')
    proc.stdin.flush()
    return bytes(echoed) + read_prompt(sel, proc.stdout, log, deadline)


def check_record(result, case, *, reset_reason=3, text_fields=True):
    name, cpu, kind, detail = case
    matches = RECORD.findall(result)
    reason = RESET_REASON.search(result)
    assert len(matches) == 1, result[-4000:]
    if reset_reason is not None:
        assert reason and int(reason[1]) == reset_reason, result[-4000:]
    observed_kind, observed_detail, observed_cpu, pid, task, pc, sp, source = matches[0]
    assert (observed_kind, int(observed_detail), int(observed_cpu)) == (kind, detail, cpu), matches
    assert int(pid) > 0, matches
    assert task.startswith(b'retained_crash') if text_fields else task == b'-', matches
    assert int(pc, 16) != 0 and int(sp, 16) != 0, matches
    if name == 'stack' and text_fields:
        assert source.startswith(b'nxsched_checkstack'), matches
    print(f'PASS: {name} on CPU {cpu}: {matches[0]!r}', flush=True)
    return matches[0]


def exercise(qemu, image, output, machine, nm):
    # Single-threaded TCG preserves two guest cores while serializing emulator
    # reset events. Parallel TCG intermittently leaves the peer in old code.
    arm = machine == 'mps2-an521'
    command = [qemu, '-machine', machine, '-display', 'none',
               '-serial', 'stdio', '-monitor', 'none', '-nic', 'none']
    if arm:
        command += ['-kernel', str(image.resolve())]
        cases = [(name, 0, kind, (1 << 16) if name == 'panic' else detail)
                 for name, _, kind, detail in FAULT_CASES]
        boot_marker = re.compile(rb'MPS2 compact crash fixture boot')
    else:
        command += ['-smp', '2', '-accel', 'tcg,thread=single', '-snapshot',
                    '-drive', f'file={image.resolve()},if=mtd,format=raw']
        cases = FAULT_CASES
        boot_marker = RESET_REASON
    abort_range = None
    if nm:
        elf = image if arm else image.parent / 'nuttx'
        symbols = subprocess.check_output([nm, '-S', '--defined-only', elf], text=True)
        match = re.search(r'^([0-9a-fA-F]+) ([0-9a-fA-F]+) [tT] abort$', symbols, re.M)
        assert match, 'abort symbol is missing from the exact firmware ELF'
        start, size = (int(x, 16) for x in match.groups())
        abort_range = range(start, start + size)
    with output.open('wb') as log, subprocess.Popen(
            command, stdin=subprocess.PIPE, stdout=subprocess.PIPE,
            stderr=subprocess.STDOUT, bufsize=0) as proc, selectors.DefaultSelector() as sel:
        sel.register(proc.stdout, selectors.EVENT_READ)

        def prompt():
            return read_prompt(sel, proc.stdout, log)

        def run(command):
            return send_command(proc, sel, log, command)

        try:
            boot = prompt()
            assert boot_marker.search(boot) and not RECORD.search(boot), boot[-2000:]
            normal = run('retained_crash fallible')
            assert b'Fallible allocation recovered' in normal and not boot_marker.search(normal), normal
            last = {}
            for case in cases:
                command = f'retained_crash {case[0]}'
                if not arm:
                    command += f' {case[1]}'
                result = run(command)
                assert boot_marker.search(result), result[-4000:]
                last[case[1]] = check_record(result, case, reset_reason=None if arm else 3,
                                             text_fields=not arm)
                if case[0] == 'abort' and abort_range is not None:
                    pc = int(last[case[1]][5], 16)
                    assert pc in abort_range, f'Native abort caller PC {pc:#x} lies outside abort'
                    print('PASS: native abort caller PC resolves to abort', flush=True)
                normal = run('retained_crash fallible')
                assert b'Fallible allocation recovered' in normal and not boot_marker.search(normal), normal
            reset = run('reboot')
            reason = RESET_REASON.search(reset)
            assert boot_marker.search(reset) and not RECORD.search(reset), reset[-4000:]
            if not arm:
                assert reason and int(reason[1]) == 3, reset[-4000:]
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
    parser.add_argument('--machine', choices=['esp32s3', 'mps2-an521'], default='esp32s3')
    parser.add_argument('--nm', help='target nm to verify the native abort caller address')
    args = parser.parse_args()
    exercise(args.qemu, args.image, args.output, args.machine, args.nm)
