#!/usr/bin/env python3
"""Verify full-rate recorded navigation and memory on the ARMv8-M QEMU proxy."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import re
import selectors
import subprocess
import sys
import time

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
from fusion_playback import resources, validate_recorded


FATAL = re.compile(rb'Assertion failed|panicked at|PANIC|[Uu]sage [Ff]ault|[Hh]ard [Ff]ault|Stack pointer .* not within the stack|dump_tasks:')
CPU = re.compile(r'REPLAY_CPU elapsed_us=(\d+) idle_us=(\d+) fusion_us=(\d+)')
ALLOC = re.compile(r'^REPLAY_ALLOC begin_ms=(\d+) end_ms=(\d+) imu=(\d+) gnss=(\d+) fusion=(\d+) total=(\d+)$', re.M)
ALLOC_EOF = re.compile(r'^REPLAY_ALLOC_EOF imu=(\d+) gnss=(\d+) fusion=(\d+) total=(\d+)$', re.M)


def execute(args):
    command = [args.qemu, '-machine', 'mps2-an521', '-display', 'none', '-serial', 'stdio',
               '-monitor', 'none', '-nic', 'none', '-no-reboot', '-icount',
               f'shift={args.shift},sleep=off', '-kernel', str(args.image)]
    captured = bytearray()
    pending = bytearray()
    with subprocess.Popen(command, stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                          stderr=subprocess.STDOUT) as process, (args.output/'console.log').open('wb') as log:
        selector = selectors.DefaultSelector()
        selector.register(process.stdout, selectors.EVENT_READ)

        def until(marker, timeout):
            deadline = time.monotonic() + timeout
            while time.monotonic() < deadline:
                offset = pending.find(marker)
                if offset >= 0:
                    del pending[:offset + len(marker)]
                    return
                if not selector.select(timeout=.25):
                    if process.poll() is not None:
                        raise RuntimeError('QEMU exited before the expected marker')
                    continue
                data = os.read(process.stdout.fileno(), 32768)
                if not data:
                    raise RuntimeError('QEMU console closed')
                captured.extend(data)
                pending.extend(data)
                log.write(data)
                log.flush()
                if FATAL.search(pending):
                    # Preserve the remaining exception registers and stack dump.
                    fault_deadline = time.monotonic() + 1
                    while time.monotonic() < fault_deadline and len(captured) < 8 * 1024 * 1024:
                        if not selector.select(timeout=.1):
                            continue
                        extra = os.read(process.stdout.fileno(), 32768)
                        if not extra:
                            break
                        captured.extend(extra)
                        log.write(extra)
                    raise RuntimeError('guest reported a fatal diagnostic')
                if len(captured) > 8 * 1024 * 1024:
                    raise RuntimeError('guest console exceeded its diagnostic bound')
            raise RuntimeError(f'timed out waiting for {marker!r}')

        def send(text):
            for value in (text + '\n').encode():
                process.stdin.write(bytes([value]))
                process.stdin.flush()
                time.sleep(.002)

        try:
            until(b'nsh> ', 20)
            for text in ('echo NXRS_PLAYBACK_HEAP before', 'cat /proc/meminfo', 'stackmonitor_start'):
                send(text)
                until(b'nsh> ', 10)
            send('motion_replay')
            until(b'REPLAY_JOINED', args.timeout)
            until(b'nsh> ', 10)
            for text in ('stackmonitor_stop', 'echo NXRS_PLAYBACK_HEAP after', 'cat /proc/meminfo'):
                send(text)
                until(b'nsh> ', 10)
        finally:
            selector.close()
            process.terminate()
            try:
                process.wait(timeout=5)
            except subprocess.TimeoutExpired:
                process.kill()
                process.wait(timeout=5)
    return captured.decode('utf-8', errors='replace').replace('\r', '')


def cpu_load(text):
    samples = [tuple(map(int, sample)) for sample in CPU.findall(text)]
    assert len(samples) >= 24, 'missing recorded CPU samples'
    windows = []
    for (start, idle_before, fusion_before), (end, idle_after, fusion_after) in zip(samples, samples[1:]):
        span = end - start
        idle = idle_after - idle_before
        fusion = fusion_after - fusion_before
        assert span > 0 and idle >= 0 and fusion >= 0 and idle + fusion <= span, 'invalid scheduler occupancy counters'
        windows.append({'start_s': start/1e6, 'end_s': end/1e6, 'busy_percent': 100*(1-idle/span),
                        'fusion_percent': 100*fusion/span})
    span = samples[-1][0] - samples[0][0]
    idle = samples[-1][1] - samples[0][1]
    fusion = samples[-1][2] - samples[0][2]
    assert idle > 0 and fusion > 0, 'guest occupancy counters did not advance'
    return {'mean_busy_percent': 100*(1-idle/span), 'mean_fusion_percent': 100*fusion/span,
            'windows': windows, 'virtual_seconds': span/1e6}


def allocation_requests(text, metadata):
    rows = ALLOC.findall(text)
    assert len(rows) == 1, 'missing or repeated native allocation observation'
    begin, end, imu, gnss, fusion, total = map(int, rows[0])
    duration_ms = metadata['time']['duration_us'] / 1000
    for gap in metadata['gnss_gaps']:
        assert begin < gap['previous_relative_us'] / 1000, 'allocation window misses outage start'
        assert end >= gap['next_relative_us'] / 1000, 'allocation window misses GNSS recovery'
    assert 0 <= begin <= 5_000 and begin < end and end >= duration_ms - 1000, 'incomplete allocation window'
    assert imu + gnss + fusion <= total, 'invalid native request count'
    assert (imu, gnss, fusion) == (0, 0, 0), 'native allocation during steady recorded navigation'
    eof_rows = ALLOC_EOF.findall(text)
    assert len(eof_rows) == 1, 'missing or repeated terminal source allocation observation'
    eof_imu, eof_gnss, eof_fusion, eof_total = map(int, eof_rows[0])
    assert eof_imu + eof_gnss + eof_fusion <= eof_total, 'invalid terminal native request count'
    return {'begin_ms': begin, 'end_ms': end, 'imu_acquire': imu, 'gnss_acquire': gnss,
            'fusion_service': fusion, 'all_heap_requests': total,
            'through_eof': {'imu_acquire': eof_imu, 'gnss_acquire': eof_gnss,
                            'fusion_service': eof_fusion, 'all_heap_requests': eof_total}}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    for name in ('image', 'recording', 'metadata', 'output'):
        parser.add_argument(f'--{name}', type=Path, required=True)
    parser.add_argument('--qemu', default='qemu-system-arm')
    parser.add_argument('--shift', type=int, default=3)
    parser.add_argument('--timeout', type=int, default=300)
    args = parser.parse_args()
    args.output.mkdir(parents=True, exist_ok=True)
    metadata = json.loads(args.metadata.read_text())
    data = args.recording.read_bytes()
    assert hashlib.sha256(data).hexdigest() == metadata['output']['sha256'], 'recording digest mismatch'
    assert args.image.read_bytes().count(data) == 1, 'expected one complete recording in the Cortex-M33 image'
    started = time.monotonic()
    try:
        text = execute(args)
        result = validate_recorded(metadata, text, {'motion'})
        counts = metadata['streams']
        assert f"REPLAY_DRAINED imu={counts['imu']['rows']} gnss={counts['gnss']['rows']}" in text, 'input did not drain before retirement'
        assert 'REPLAY_HAL_DROPS imu=0 gnss=0' in text
        assert 'REPLAY_SOURCE_RETIRED' in text, 'filter replacement was not exercised'
        result['resources'] = resources(text, imu_count=1, owner='motion_replay')
        result['cpu'] = cpu_load(text)
        result['resources']['allocation_requests'] = allocation_requests(text, metadata)
        assert result['cpu']['virtual_seconds'] >= metadata['time']['duration_us']/1e6 - 1, 'incomplete guest CPU measurement'
        result['resources']['cpu_timing'] = 'guest monotonic scheduler-switch accounting'
        result.update(recording_sha256=metadata['output']['sha256'], image_sha256=hashlib.sha256(args.image.read_bytes()).hexdigest(),
                      icount_shift=args.shift, host_seconds=time.monotonic()-started,
                      qemu_version=subprocess.check_output([args.qemu, '--version'], text=True).splitlines()[0])
        (args.output/'report.json').write_text(json.dumps(result, indent=2)+'\n')
        print(json.dumps(result, indent=2))
    except (AssertionError, RuntimeError, OSError, ValueError, KeyError) as error:
        (args.output/'failure.json').write_text(json.dumps({'error': str(error), 'host_seconds': time.monotonic()-started})+'\n')
        parser.exit(1, f'FAIL: {error}\n')


if __name__ == '__main__':
    main()
