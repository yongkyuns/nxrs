#!/usr/bin/env python3
"""Run and independently check the ESP32-S3 public clock-control witness."""
import argparse
import hashlib
import importlib.util
import json
from pathlib import Path
import re
import unittest

HERE = Path(__file__).resolve().parent


def load(name, path):
    spec = importlib.util.spec_from_file_location(name, path)
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


RUNNER = load('nuttx_time_runner', HERE.parent / 'run.py')
IDENTITY = load('nuttx_time_identity', HERE.parent / 'udp-progress/run.py')


def integer(row, key, minimum=0):
    value = row[key]
    assert type(value) is int and value >= minimum, f'invalid {key}'
    return value


def verify(text, status, mode):
    assert not any(word in text for word in ('PANIC', 'panic:', 'panicked at', 'Assertion failed'))
    assert re.findall(r'^NXRS_STATUS_([0-9]+)\s*$', status.replace('\r', ''), re.M) == ['0']
    rows = [json.loads(line.removeprefix('ESP_TIME '))
            for line in text.replace('\r', '').splitlines() if line.startswith('ESP_TIME ')]
    if mode == 'footprint':
        assert not rows
        return
    assert mode == 'contract'
    kinds = ['begin', 'phase', 'phase', 'pending', 'phase', 'pending',
             'replacement', 'replacement', 'operations', *(['wait'] * 4), 'complete']
    assert [row['kind'] for row in rows] == kinds, 'incomplete or reordered transcript'
    assert rows[0] == dict(kind='begin', schema=1, tick_us=1000,
                          reference_hz=1000000, slew_rate_ppm=500)
    for row, name, request in zip((rows[1], rows[2], rows[4]),
                                  ('baseline', 'positive', 'negative'), (0, 4000, -4000)):
        assert row['name'] == name and row['request_us'] == request
        elapsed = integer(row, 'reference_ns', 6_000_000_000)
        assert elapsed < 7_000_000_000
        mono, wall = integer(row, 'monotonic_ns'), integer(row, 'wall_ns')
        bound = integer(row, 'uncertainty_ns', 2_002_000)
        assert bound == (2_002_000 + integer(row, 'first_read_span_ns')
                         + integer(row, 'last_read_span_ns'))
        integer(row, 'reads', 101)
        assert row['mono_reversals'] == row['wall_reversals'] == row['jumps'] == 0
        assert 2_002_000 <= integer(row, 'max_pair_bound_ns') < 5_000_000
        assert integer(row, 'max_read_span_ns') < 3_000_000
        correction = min(abs(request) * 1000, elapsed // 2000) * (1 if request > 0 else -1)
        assert abs(mono - elapsed) <= bound
        assert abs(wall - mono - correction) <= bound
        if request:
            assert bound < abs(correction), 'cannot distinguish an unapplied correction'
    previous_end = rows[1]['reference_ns']
    for row, phase, name, request in ((rows[3], rows[2], 'positive', 4000),
                                      (rows[5], rows[4], 'negative', -4000)):
        assert row['name'] == name and row['request_us'] == request
        elapsed = integer(row, 'elapsed_ns', 6_000_000_000)
        start, admitted = integer(row, 'request_start_ref_ns'), integer(row, 'request_end_ref_ns')
        before, after = integer(row, 'query_start_ref_ns'), integer(row, 'query_end_ref_ns')
        assert previous_end <= start <= admitted < before <= after and elapsed == before - admitted
        assert elapsed >= phase['reference_ns']
        pending, cancelled = row['pending_us'], row['cancelled_us']
        assert type(pending) is int and type(cancelled) is int
        assert 0 < pending * request and 0 < cancelled * request
        assert abs(cancelled) <= abs(pending) <= abs(request)
        bound = integer(row, 'uncertainty_us', 1)
        assert bound == 2 + (admitted - start + after - before + 1_000_000 + 1_999_999) // 2_000_000
        assert bound < 20
        expected = max(0, abs(request) - elapsed // 2_000_000) * (1 if request > 0 else -1)
        assert abs(pending - expected) <= bound
        cancel_start, cancel_end = integer(row, 'cancel_start_ref_ns'), integer(row, 'cancel_end_ref_ns')
        assert after <= cancel_start <= cancel_end
        cancel_bound = integer(row, 'cancel_uncertainty_us', 1)
        assert cancel_bound == 2 + (cancel_end - before + 1_000_000 + 1_999_999) // 2_000_000
        assert cancel_bound < 20 and abs(cancelled - pending) <= cancel_bound
        previous_end = cancel_end
    for row, request in zip(rows[6:8], (2_500_123, -2_500_123)):
        assert row['request_us'] == request and row['rejected_unchanged'] is True
        bound = integer(row, 'uncertainty_us', 1)
        before, after = integer(row, 'start_ref_ns'), integer(row, 'end_ref_ns')
        assert previous_end <= before <= after
        assert bound == 2 + (after - before + 1_000_000 + 1_999_999) // 2_000_000
        assert bound < 20
        for key, expected in (('queried_us', request), ('previous_us', row['queried_us']),
                              ('current_us', -request)):
            assert type(row[key]) is int and abs(row[key] - expected) <= bound
        previous_end = after
    assert rows[8] == dict(kind='operations', exclusive=True, reopened=True,
                           drop_preserved=True, set_cleared=True)
    for row, name, shift in zip(rows[9:13], ('positive', 'negative', 'step_forward', 'step_backward'),
                                (100_000, -100_000, 3_000_000_000, -3_000_000_000)):
        assert row['name'] == name and row['requested_sleep_ns'] == 600_000_000
        begin, end = integer(row, 'sleep_start_ref_ns'), integer(row, 'sleep_end_ref_ns')
        assert previous_end <= begin < end
        assert begin + integer(row, 'sleep_start_span_ns') < integer(row, 'action_start_ref_ns')
        assert integer(row, 'action_start_ref_ns') <= integer(row, 'action_end_ref_ns')
        assert integer(row, 'action_end_ref_ns') < end - integer(row, 'sleep_end_span_ns')
        elapsed, mono = integer(row, 'reference_ns'), integer(row, 'monotonic_ns')
        assert elapsed == end - begin
        bound = integer(row, 'uncertainty_ns', 2_002_000)
        assert bound == 2_002_000 + row['sleep_start_span_ns'] + row['sleep_end_span_ns']
        assert bound < 5_000_000
        assert abs(mono - elapsed) <= bound
        assert row['expected_wall_shift_ns'] == shift and type(row['wall_ns']) is int
        assert abs(row['wall_ns'] - mono - shift) <= bound
        assert elapsed + bound >= 600_000_000 and elapsed <= 650_000_000 + bound
        previous_end = end
    assert rows[-1]['schema'] == 1
    assert 20_000_000_000 < integer(rows[-1], 'reference_elapsed_ns') < 120_000_000_000
    assert previous_end <= rows[-1]['reference_elapsed_ns']


def run(args):
    build = args.image.resolve().parents[1]
    config_path = build / 'resolved.config'
    config = config_path.read_text().splitlines()
    for required in ('CONFIG_ARCH_CHIP_ESP32S3=y', 'CONFIG_ESP32S3_SYSTIMER_CLOCK=y',
                     'CONFIG_USEC_PER_TICK=1000'):
        assert required in config, f'missing admission: {required}'
    forbidden = ('RTC', 'RTC_HIRES', 'PM', 'SMP', 'SCHED_TICKLESS', 'ESP32S3_TIMER3',
                 'ESPRESSIF_AUTO_SLEEP', 'ESP32S3_AUTO_SLEEP')
    assert not any(f'CONFIG_{name}=y' in config for name in forbidden)
    if not args.footprint:
        assert 'CONFIG_ARCH_HAVE_TIMEKEEPING=y' in config
        assert 'CONFIG_CLOCK_TIMEKEEPING=y' in config and 'CONFIG_CLOCK_ADJTIME=y' in config
    abi = json.loads((build / 'abi-report.json').read_text())
    assert abi['target'] == 'xtensa-esp32s3-nuttx' and abi['probe_abi_compatible']
    assert not abi['errors']
    digest = lambda path: hashlib.sha256(path.read_bytes()).hexdigest()
    assert digest(config_path) == abi['config_sha256']
    merged = args.image.with_name('nuttx.merged.bin')
    IDENTITY.verify_images((build / 'binaries.sha256').read_text(),
                           digest(args.image), digest(merged), digest(config_path))
    mode, command = ('footprint', 'time_size') if args.footprint else ('contract', 'esp_time')
    original = RUNNER.qemu_command

    def qemu_command(*a, **k):
        invocation = original(*a, **k)
        if args.qemu_dir:
            directory = args.qemu_dir.resolve()
            assert (directory / 'qemu-system-xtensa').is_file()
            assert (directory / 'esp32s3_rev0_rom.bin').is_file()
            invocation = [str(directory / 'qemu-system-xtensa'), '-L', str(directory), *invocation[1:]]
        if not args.footprint and not args.uncontrolled:
            invocation += ['-icount', 'shift=3,sleep=off']
        return invocation

    RUNNER.qemu_command = qemu_command
    RUNNER.run_cases(args.image, args.output, [(mode, command)] * args.repeat, verify,
                     esp32_image=merged)


class OracleTests(unittest.TestCase):
    def test_no_qualification_from_empty_failed_or_panicked_capture(self):
        verify('', 'NXRS_STATUS_0', 'footprint')
        for text, status, mode in (('', 'NXRS_STATUS_0', 'contract'),
                                   ('', 'NXRS_STATUS_1', 'footprint'),
                                   ('PANIC', 'NXRS_STATUS_0', 'footprint'),
                                   ('', 'NXRS_STATUS_0\nNXRS_STATUS_0', 'footprint')):
            with self.subTest(text=text, status=status, mode=mode), self.assertRaises(AssertionError):
                verify(text, status, mode)

    def test_retained_captures_and_corruption_controls(self):
        captures = sorted((HERE / 'results/contract').glob('console-*-contract.log'))
        if not captures:
            self.skipTest('retained target captures not yet available')
        for path in captures:
            text = path.read_text()
            verify(text, text, 'contract')
            lines = [line for line in text.splitlines() if line.startswith('ESP_TIME ')]
            rows = [json.loads(line.removeprefix('ESP_TIME ')) for line in lines]
            corruptions = [rows[:-1], rows + [rows[-1]], rows[1:]]
            for index, field, value in ((2, 'wall_reversals', 1), (2, 'wall_ns', rows[2]['monotonic_ns']),
                                         (3, 'pending_us', 4000), (6, 'rejected_unchanged', False),
                                         (3, 'cancelled_us', 1), (5, 'cancelled_us', -1),
                                         (7, 'start_ref_ns', rows[6]['start_ref_ns'] - 1),
                                         (13, 'reference_elapsed_ns', rows[12]['sleep_end_ref_ns'] - 1),
                                         (9, 'action_end_ref_ns', rows[9]['sleep_end_ref_ns']),
                                         (12, 'reference_ns', 3_000_000_000)):
                changed = [dict(row) for row in rows]
                changed[index][field] = value
                corruptions.append(changed)
            for changed in corruptions:
                with self.assertRaises(AssertionError):
                    verify('\n'.join('ESP_TIME ' + json.dumps(row) for row in changed),
                           'NXRS_STATUS_0', 'contract')


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--self-test', action='store_true')
    parser.add_argument('--image', type=Path)
    parser.add_argument('--output', type=Path, default=Path('target/esp32s3-time/captures'))
    parser.add_argument('--footprint', action='store_true')
    parser.add_argument('--qemu-dir', type=Path,
                        help='binary and ROM directory from tools/build-tracker-qemu.sh')
    parser.add_argument('--uncontrolled', action='store_true',
                        help='omit instruction counting for an ordinary-QEMU diagnostic')
    parser.add_argument('--repeat', type=int, default=3)
    args = parser.parse_args()
    if args.self_test:
        unittest.main(argv=[__file__])
    elif not args.image or not args.image.is_file() or not 1 <= args.repeat <= 10:
        parser.error('--image must name the kernel and --repeat must be between 1 and 10')
    else:
        run(args)
