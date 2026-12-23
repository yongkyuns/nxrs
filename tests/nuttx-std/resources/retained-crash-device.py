#!/usr/bin/env python3
"""Verify fatal records over a physical USB console after warm reset."""
import argparse
from pathlib import Path
import runpy
import time

from rtos_harness.serial_console import SerialConsole

oracle = runpy.run_path(str(Path(__file__).with_name('retained-crash.py')))


def connect(port, output, label):
    deadline = time.monotonic() + 20
    attempt = 0
    while True:
        attempt += 1
        console = SerialConsole(port, output / f'{label}-{attempt}.log', timeout=3)
        try:
            console.synchronize()
            return console
        except (OSError, RuntimeError, TimeoutError):
            if time.monotonic() >= deadline:
                raise
            time.sleep(0.25)


def boot_log(console):
    return console.shell('cat /dev/kmsg').encode()


def fallible(console):
    response = console.shell('retained_crash fallible')
    assert 'Fallible allocation recovered' in response, response


def exercise(port, output, board):
    pico = board == 'pico2w'
    software_reset = 2 if pico else 3
    watchdog_reasons = (1,) if pico else (7, 11)
    cases = list(oracle['FAULT_CASES'])
    if pico:
        # UDF sets the Cortex-M33 CFSR's undefined-instruction bit.
        cases[1] = ('panic', 0, b'exception', 1 << 16)

    console = connect(port, output, 'first-fault')

    def reset(command, label):
        nonlocal console
        offset = len(console.raw)
        try:
            return console.shell(command, timeout=15)
        except (OSError, RuntimeError, TimeoutError):
            if not pico:
                raise
            # Pico CDC disappears on a real reset. The next boot's native
            # reason and fresh record independently establish the reset.
            response = console.raw[offset:].decode(errors='replace')
            console = connect(port, output, label)
            return response

    def trigger(case):
        name, cpu, _, _ = case
        response = reset(f'retained_crash {name} {cpu}', name)
        if not pico:
            assert 'RTC_SW_SYS_RST' in response, response[-2000:]
        record = oracle['check_record'](boot_log(console), case,
                                        reset_reason=software_reset, text_fields=not pico)
        fallible(console)
        return record

    try:
        boot = boot_log(console)
        if pico and oracle['RECORD'].search(boot):
            reset('reboot', 'initial-reboot')
            boot = boot_log(console)
        assert oracle['RESET_REASON'].search(boot) and not oracle['RECORD'].search(boot), boot
        fallible(console)
        ps = console.shell('ps')
        assert 'CPU0 IDLE' in ps and 'CPU1 IDLE' in ps, ps
        last = {cases[0][1]: trigger(cases[0])}
        # CoreS3 USB reopen can generate another reset. On Pico send the
        # ordinary reboot command if the reopen leaves the kernel running.
        console.close()
        console = connect(port, output, 'remaining-faults')
        boot = boot_log(console)
        reason = oracle['RESET_REASON'].search(boot)
        if pico or reason is None:
            reset('reboot', 'history-reboot')
            boot = boot_log(console)
            reason = oracle['RESET_REASON'].search(boot)
        expected = (software_reset,) if pico else (3, 21, 22)
        assert reason and int(reason[1]) in expected, boot
        assert not oracle['RECORD'].search(boot), boot
        assert last[cases[0][1]] in oracle['HISTORY'].findall(boot), boot
        print(f'PASS: retained history survived second reset reason {reason[1].decode()}', flush=True)
        for case in cases[1:]:
            last[case[1]] = trigger(case)
        response = reset('retained_crash watchdog 1', 'watchdog')
        assert 'WATCHDOG EXPIRING' in response, response[-2000:]
        boot = boot_log(console)
        reason = oracle['RESET_REASON'].search(boot)
        assert reason and int(reason[1]) in watchdog_reasons, boot
        assert not oracle['RECORD'].search(boot), boot
        assert set(oracle['HISTORY'].findall(boot)) == set(last.values()), boot
        print(f'PASS: hardware watchdog reset reason {reason[1].decode()}, no fresh crash', flush=True)
        fallible(console)
        reset('reboot', 'ordinary-reboot')
        boot = boot_log(console)
        reason = oracle['RESET_REASON'].search(boot)
        assert reason and int(reason[1]) == software_reset and not oracle['RECORD'].search(boot), boot
        assert set(oracle['HISTORY'].findall(boot)) == set(last.values()), boot
        print('PASS: ordinary reboot preserves history without a fresh crash', flush=True)
        fallible(console)
    finally:
        console.close()


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--port', required=True)
    parser.add_argument('--output', type=Path, required=True)
    parser.add_argument('--board', choices=['cores3', 'pico2w'], default='cores3')
    args = parser.parse_args()
    exercise(args.port, args.output, args.board)
