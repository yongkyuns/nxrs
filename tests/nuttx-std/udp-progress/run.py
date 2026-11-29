#!/usr/bin/env python3
"""Check bounded raw-TUN UDP progress or the original unbuffered send defect."""
import argparse
import hashlib
import importlib.util
import json
from pathlib import Path
import re

HERE = Path(__file__).resolve().parent
SPEC = importlib.util.spec_from_file_location('nuttx_runner', HERE.parent / 'run.py')
RUNNER = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(RUNNER)
PREFIX = ['UDP_PROGRESS_BEGIN', 'UDP_PROGRESS_TUN_HELD', 'UDP_PROGRESS_SEND_BEGIN']
CHECKS = [
    'UDP_PROGRESS_CHECK queue-full-and-receive',
    'UDP_PROGRESS_CHECK cancel-and-rebind',
    'UDP_PROGRESS_CHECK echo-and-release',
]


def markers(text):
    assert not any(word in text for word in ('PANIC', 'panic:', 'panicked at', 'Assertion failed'))
    return [line for line in text.replace('\r', '').splitlines() if line.startswith('UDP_PROGRESS_')]


def verify(text, status, mode, heads):
    assert mode == 'pass'
    lines = markers(text)
    assert lines[:6] == PREFIX + CHECKS and lines[-1:] == ['UDP_PROGRESS_COMPLETE']
    assert len(lines) == 8, 'incomplete or duplicate progress result'
    timing = re.fullmatch(
        r'UDP_PROGRESS_TIMING queued=([1-9][0-9]*) send_us=([0-9]+) recv_us=([0-9]+) close_us=([0-9]+)',
        lines[6],
    )
    assert timing is not None, 'missing operation timings'
    count, *times = map(int, timing.groups())
    assert count == heads and all(value < 100_000 for value in times)
    assert re.findall(r'^NXRS_STATUS_([0-9]+)\s*$', status.replace('\r', ''), re.M) == ['0']


def verify_images(receipt, kernel_hash, merged_hash, config_hash):
    records = {}
    for line in receipt.splitlines():
        entry = re.fullmatch(r'([0-9a-f]{64})  (.+)', line)
        assert entry is not None, 'malformed binaries.sha256 entry'
        digest, path = entry.groups()
        assert records.get(path, digest) == digest, 'conflicting binary hashes'
        records[path] = digest
    kernels = [path for path in records if Path(path).parts[-2:] == ('nuttx', 'nuttx')]
    assert len(kernels) == 1, 'missing or ambiguous build kernel'
    recorded_kernel = kernels[0]
    assert records[recorded_kernel] == kernel_hash, 'kernel differs from build receipt'
    # Preserve the recorded sibling relationship when a frozen build is moved.
    recorded_merged = str(Path(recorded_kernel).with_name('nuttx.merged.bin'))
    assert records.get(recorded_merged) == merged_hash, 'merged image differs from build receipt'
    recorded_config = str(Path(recorded_kernel).parent.parent / 'resolved.config')
    assert records.get(recorded_config) == config_hash, 'configuration differs from build receipt'


def self_test():
    lines = PREFIX + CHECKS + [
        'UDP_PROGRESS_TIMING queued=1 send_us=1 recv_us=2 close_us=3',
        'UDP_PROGRESS_COMPLETE',
    ]
    good = '\n'.join(lines)
    verify(good, 'NXRS_STATUS_0', 'pass', 1)
    reordered = lines.copy()
    reordered[3], reordered[4] = reordered[4], reordered[3]
    invalid = [
        (good.replace(CHECKS[0], ''), 'NXRS_STATUS_0'),
        (good + '\nUDP_PROGRESS_COMPLETE', 'NXRS_STATUS_0'),
        ('\n'.join(reordered), 'NXRS_STATUS_0'),
        (good, 'NXRS_STATUS_1'),
        (good.replace('queued=1', 'queued=0'), 'NXRS_STATUS_0'),
        (good.replace('queued=1', 'queued=2'), 'NXRS_STATUS_0'),
        (good.replace('close_us=3', 'close_us=100000'), 'NXRS_STATUS_0'),
        (good + '\npanicked at failure', 'NXRS_STATUS_0'),
    ]
    for text, status in invalid:
        try:
            verify(text, status, 'pass', 1)
        except AssertionError:
            continue
        raise AssertionError('invalid progress transcript accepted')
    print(f'PASS: progress verifier and {len(invalid)} rejection controls')
    kernel_hash, merged_hash, config_hash = ('1' * 64, '2' * 64, '3' * 64)
    kernel = f'{kernel_hash}  /original/build/nuttx/nuttx\n'
    merged = f'{merged_hash}  /original/build/nuttx/nuttx.merged.bin\n'
    config = f'{config_hash}  /original/build/resolved.config\n'
    verify_images(kernel + merged + config, kernel_hash, merged_hash, config_hash)
    invalid_images = [
        (kernel + merged + config, kernel_hash, kernel_hash, config_hash),
        (kernel + merged.replace(merged_hash, 'invalid') + config, kernel_hash, merged_hash, config_hash),
        (kernel + config, kernel_hash, merged_hash, config_hash),
        (kernel + merged + kernel.replace(kernel_hash, merged_hash) + config, kernel_hash, merged_hash, config_hash),
        (kernel + merged.replace('/original/', '/unrelated/') + config, kernel_hash, merged_hash, config_hash),
        (kernel + merged, kernel_hash, merged_hash, config_hash),
    ]
    for values in invalid_images:
        try:
            verify_images(*values)
        except AssertionError:
            continue
        raise AssertionError('invalid boot image identity accepted')
    print(f'PASS: build image identity and {len(invalid_images)} rejection controls')


def run(args):
    firmware = args.image.resolve().parents[1]
    abi = json.loads((firmware / 'socket-abi-report.json').read_text())
    assert abi['socket_abi_compatible'] and not abi['errors'], 'socket ABI not qualified'
    assert abi['target'] == 'xtensa-esp32s3-nuttx'
    kernel_hash = hashlib.sha256(args.image.read_bytes()).hexdigest()
    assert kernel_hash == abi['image_sha256'], 'changed kernel'
    config_bytes = (firmware / 'resolved.config').read_bytes()
    config_hash = hashlib.sha256(config_bytes).hexdigest()
    assert config_hash == abi['config_sha256'], 'changed configuration'
    config = config_bytes.decode().splitlines()
    for required in ('CONFIG_NET_TUN=y', 'CONFIG_NET_IPv4=y', 'CONFIG_NET_UDP=y',
                     '# CONFIG_NET_IPv6 is not set', '# CONFIG_NET_UDP_NOTIFIER is not set',
                     '# CONFIG_NET_SOLINGER is not set'):
        assert required in config, f'missing admission: {required}'
    image = args.image.with_name('nuttx.merged.bin')
    assert image.is_file(), 'missing ESP32-S3 merged image'
    merged_hash = hashlib.sha256(image.read_bytes()).hexdigest()
    verify_images((firmware / 'binaries.sha256').read_text(), kernel_hash, merged_hash, config_hash)
    if args.expect_blocked_send:
        assert '# CONFIG_NET_UDP_WRITE_BUFFERS is not set' in config
        try:
            RUNNER.run_cases(args.image, args.output, [('negative', 'udp_progress negative')],
                             lambda *values: verify(*values, 0), esp32_image=image)
        except TimeoutError:
            text = (args.output / 'console-0-negative.log').read_text()
            assert markers(text) == PREFIX, 'timeout did not occur at the stalled send'
            result = json.loads((args.output / 'results.json').read_text())
            assert len(result) == 1 and result[0]['error'] == 'NuttX console deadline exceeded'
            (args.output / 'expected-block.json').write_text(json.dumps({
                'unbuffered_send_blocked': True,
                'kernel_sha256': abi['image_sha256'],
                'config_sha256': abi['config_sha256'],
                'merged_image_sha256': merged_hash,
            }, indent=2) + '\n')
            print('PASS: original unbuffered send exceeded the external watchdog after TUN filled')
            return
        raise AssertionError('unbuffered negative control returned')
    assert 'CONFIG_NET_UDP_WRITE_BUFFERS=y' in config
    assert 'CONFIG_NET_UDP_ALLOC_WRBCHAINS=0' in config
    heads = int(next(line.split('=', 1)[1] for line in config if line.startswith('CONFIG_NET_UDP_NWRBCHAINS=')))
    assert 0 < heads < 8
    RUNNER.run_cases(args.image, args.output, [('pass', 'udp_progress pass')] * 2,
                     lambda *values: verify(*values, heads), esp32_image=image)


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--self-test', action='store_true')
    parser.add_argument('--image', type=Path)
    parser.add_argument('--output', type=Path)
    parser.add_argument('--expect-blocked-send', action='store_true')
    args = parser.parse_args()
    if args.self_test:
        self_test()
    elif not args.image or not args.output:
        parser.error('--image and --output are required')
    else:
        run(args)
