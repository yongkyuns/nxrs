#!/usr/bin/env python3
"""Run the NTP contract or minimal consumer on an ABI-qualified MPS2 image."""
import argparse
import hashlib
import importlib.util
import json
from pathlib import Path
import re

HERE = Path(__file__).resolve().parent
SPEC = importlib.util.spec_from_file_location('nuttx_runner', HERE.parent.parent / 'run.py')
RUNNER = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(RUNNER)
MARKERS = [
    'NTP_BEGIN',
    'NTP_CHECK bootstrap-and-packet-admission',
    'NTP_CHECK silence-and-noise-deadline',
    'NTP_CHECK resume-epoch-and-fresh-sync',
    'NTP_COMPLETE',
]


def verify(text, status, mode):
    assert not any(word in text for word in ('PANIC', 'panic:', 'panicked at', 'Assertion failed'))
    lines = text.replace('\r', '').splitlines()
    markers = [line for line in lines if line.startswith('NTP_') and not line.startswith('NTP_LAYOUT ')]
    layouts = [line for line in lines if line.startswith('NTP_LAYOUT ')]
    assert mode in ('contract', 'footprint')
    assert markers == (MARKERS if mode == 'contract' else []), 'incomplete NTP contract'
    if mode == 'contract':
        assert len(layouts) == 1, 'missing or duplicate target layout'
        layout = re.fullmatch(r'NTP_LAYOUT query_bytes=([1-9][0-9]*) receive_bytes=49', layouts[0])
        assert layout is not None, 'invalid target layout'
    else:
        assert not layouts
    assert re.findall(r'^NXRS_STATUS_([0-9]+)\s*$', status.replace('\r', ''), re.M) == ['0']


def self_test():
    text = '\n'.join([MARKERS[0], 'NTP_LAYOUT query_bytes=128 receive_bytes=49', *MARKERS[1:]])
    verify(text, 'NXRS_STATUS_0', 'contract')
    verify('', 'NXRS_STATUS_0', 'footprint')
    for bad_text, bad_status, mode in [
        (text, 'NXRS_STATUS_1', 'contract'),
        (text.replace(MARKERS[2], ''), 'NXRS_STATUS_0', 'contract'),
        (text + '\nNTP_COMPLETE', 'NXRS_STATUS_0', 'contract'),
        (text + '\npanicked at test', 'NXRS_STATUS_0', 'contract'),
        (text.replace('receive_bytes=49', 'receive_bytes=48'), 'NXRS_STATUS_0', 'contract'),
        ('', 'NXRS_STATUS_0', 'contract'),
        ('', 'NXRS_STATUS_1', 'footprint'),
    ]:
        try:
            verify(bad_text, bad_status, mode)
        except AssertionError:
            continue
        raise AssertionError('accepted an invalid NTP transcript')
    print('PASS: seven NTP transcript rejection controls')


def run(args):
    firmware = args.image.resolve().parents[1]
    abi = json.loads((firmware / 'socket-abi-report.json').read_text())
    assert abi['socket_abi_compatible'] and not abi['errors'], 'socket ABI not qualified'
    assert abi['target'] == 'thumbv8m.main-nuttx-eabi'
    assert hashlib.sha256(args.image.read_bytes()).hexdigest() == abi['image_sha256'], 'changed image'
    config = firmware / 'resolved.config'
    assert hashlib.sha256(config.read_bytes()).hexdigest() == abi['config_sha256'], 'changed configuration'
    original = RUNNER.qemu_command
    RUNNER.qemu_command = lambda *a, **k: original(*a, **k) + ['-icount', 'shift=3,sleep=off']
    cases = [('footprint', 'ntp_size')] if args.footprint else [('contract', 'ntp_test')] * 2
    RUNNER.run_cases(args.image, args.output, cases, verify, arm_mps2=True)


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--self-test', action='store_true')
    parser.add_argument('--image', type=Path)
    parser.add_argument('--footprint', action='store_true')
    parser.add_argument('--output', type=Path, default=Path('target/ntp-time/captures'))
    args = parser.parse_args()
    if args.self_test:
        self_test()
    elif not args.image or not args.image.is_file():
        parser.error('--image must name the built NuttX kernel')
    else:
        run(args)
