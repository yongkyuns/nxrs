#!/usr/bin/env python3
"""Verify fatal records over the CoreS3's physical USB console after warm reset."""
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


def trigger(console, case):
    name, cpu, _, _ = case
    reset = console.shell(f'retained_crash {name} {cpu}', timeout=15)
    assert 'RTC_SW_SYS_RST' in reset, reset[-2000:]
    record = oracle['check_record'](boot_log(console), case)
    fallible(console)
    return record


def exercise(port, output):
    cases = oracle['FAULT_CASES']
    # Opening or closing the ESP32-S3 USB Serial/JTAG endpoint can generate
    # a second reset on macOS. Normally keep the descriptor open across warm
    # resets; deliberately reopen once to check retention of reported history.
    with connect(port, output, 'first-fault') as console:
        boot = boot_log(console)
        assert oracle['RESET_REASON'].search(boot) and not oracle['RECORD'].search(boot), boot
        fallible(console)
        console.shell('ps')
        last = {cases[0][1]: trigger(console, cases[0])}
    with connect(port, output, 'remaining-faults') as console:
        boot = boot_log(console)
        reason = oracle['RESET_REASON'].search(boot)
        if reason is None:
            # Some adapters do not reset on reopen. Exercise the same second
            # reset with the normal board reset command on those adapters.
            console.shell('reboot', timeout=15)
            boot = boot_log(console)
            reason = oracle['RESET_REASON'].search(boot)
        assert reason and int(reason[1]) in (3, 21, 22), boot
        assert not oracle['RECORD'].search(boot), boot
        assert last[cases[0][1]] in oracle['HISTORY'].findall(boot), boot
        print(f'PASS: retained history survived second reset reason {reason[1].decode()}', flush=True)
        for case in cases[1:]:
            last[case[1]] = trigger(console, case)
        reset = console.shell('retained_crash watchdog 1', timeout=15)
        assert 'WATCHDOG EXPIRING' in reset, reset[-2000:]
        boot = boot_log(console)
        reason = oracle['RESET_REASON'].search(boot)
        assert reason and int(reason[1]) in (7, 11), boot
        assert not oracle['RECORD'].search(boot), boot
        assert set(oracle['HISTORY'].findall(boot)) == set(last.values()), boot
        print(f'PASS: hardware MWDT0 reset reason {reason[1].decode()}, no fresh crash', flush=True)
        fallible(console)
        console.shell('reboot', timeout=15)
        boot = boot_log(console)
        reason = oracle['RESET_REASON'].search(boot)
        assert reason and int(reason[1]) == 3 and not oracle['RECORD'].search(boot), boot
        assert set(oracle['HISTORY'].findall(boot)) == set(last.values()), boot
        print('PASS: ordinary reboot preserves history without a fresh crash', flush=True)
        fallible(console)


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--port', required=True)
    parser.add_argument('--output', type=Path, required=True)
    args = parser.parse_args()
    exercise(args.port, args.output)
