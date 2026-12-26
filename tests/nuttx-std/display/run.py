#!/usr/bin/env python3
"""Run display ownership and drawing checks through the real NuttX SPI driver."""
import argparse
import importlib.util
from pathlib import Path
import re

COMMON = Path(__file__).resolve().parents[1] / 'run.py'
spec = importlib.util.spec_from_file_location('nuttx_std_runner', COMMON)
runner = importlib.util.module_from_spec(spec)
spec.loader.exec_module(runner)
REPORTS = ['DISPLAY OWNERSHIP PASS named/default', 'DISPLAY PASS 320x240 RGB565']


def verify(text, status, _mode):
    lines = text.replace('\r', '').splitlines()
    assert [line for line in lines if line.startswith('DISPLAY ')] == REPORTS
    assert not any(value in text for value in ('PANIC', 'panic:', 'panicked at', 'Assertion failed'))
    assert re.findall(r'^NXRS_STATUS_([0-9]+)\s*$', status.replace('\r', ''), re.M) == ['0']


def self_test():
    good = '\n'.join(REPORTS)
    verify(good, 'NXRS_STATUS_0', 'display')
    controls = [(REPORTS[0], 'NXRS_STATUS_0'),
                (REPORTS[1], 'NXRS_STATUS_0'),
                (good.replace('320x240', '240x320'), 'NXRS_STATUS_0'),
                (good + '\n' + REPORTS[0], 'NXRS_STATUS_0'),
                (good + '\npanicked at', 'NXRS_STATUS_0'),
                (good, 'NXRS_STATUS_1'),
                (good, 'NXRS_STATUS_0\nNXRS_STATUS_0')]
    for text, status in controls:
        try:
            verify(text, status, 'display')
        except AssertionError:
            continue
        raise AssertionError('display check accepted an invalid transcript')
    print(f'PASS: {len(controls)} display transcript rejection controls')


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--self-test', action='store_true')
    parser.add_argument('--output', type=Path, default=Path('target/display-qualification'))
    args = parser.parse_args()
    self_test()
    if not args.self_test:
        image = args.output / 'nuttx/nuttx'
        flash = args.output / 'nuttx/nuttx.merged.bin'
        assert image.is_file() and flash.is_file(), 'final target image missing'
        runner.run_cases(image, args.output,
                         [('display', 'display_qualification')] * 2,
                         verify, esp32_image=flash)
