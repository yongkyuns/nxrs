#!/usr/bin/env python3
"""Compare the retained, existing GNSS scenarios; never launch an emulator."""
import hashlib
import json
from pathlib import Path
import re
import sys


REVISIONS = {
    'baseline': ('e2f6adc72df5044b6c2219feeff1be28158ff146', 'e166b482d2744ab0b666411d3c8e5bea204263f4'),
    'candidate': ('e54f1fc6abc2959056d0f47c40fc16470fc2688a', '041a7a2bae6489423313d3b83889ae3057937bb5'),
}
TIME_COUNTS = {
    'valid': (1, 1), 'unavailable': (1, 0), 'wrong-pin': (0, 0),
    'truncated': (1, 0), 'delayed': (1, 0), 'receiver-utc': (1, 0), 'ppp-loss': (2, 0),
}
ORBIT_COUNTS = {
    'live': [(1, 'NXA1', 4)], 'predicted': [(1, 'NXA1', 2), (2, 'NXT1', 2)],
    'artifact-malformed': [(1, 'NXA1', 0)], 'artifact-truncated': [(1, 'NXA1', 0)],
    'artifact-loss': [(1, 'NXA1', 0)],
}
STACK = re.compile(r'(?:PASS|WARN): ([\w-]+) \(TID (\d+)\) has (\d+)/(\d+) B free')


def stack_peaks(text):
    results = {}
    for name, tid, free, size in STACK.findall(text):
        free, size = int(free), int(size)
        assert size > 0 and 100 * free >= 15 * size, f'{name}: below existing 15% floor'
        sample = {'tid': int(tid), 'free': free, 'capacity': size, 'used': size - free,
                  'free_percent': 100 * free / size}
        if name not in results or sample['free_percent'] < results[name]['free_percent']:
            results[name] = sample
    assert set(results) == {'motion_tracker', 'tracker-links', 'tracker-collector',
                            'imu-acquire', 'gnss-acquire', 'cellular', 'touch'}
    return results


def semantic_observation(row):
    case = row['case']
    assert row['passed_existing_oracle'] is True, f'{case}: original scenario failed'
    queries = [item['protocol'] for item in row['queries']]
    if case in TIME_COUNTS:
        query_count, seed_count = TIME_COUNTS[case]
        assert queries == ['NXT1'] * query_count
        orbital = []
    else:
        queries_expected = ['NXA1', 'NXT1'] if case == 'predicted' else (
            ['NXA1', 'NXA1'] if case == 'artifact-loss' else ['NXA1'])
        assert queries == queries_expected
        seed_count = 2 if case == 'predicted' else 1 if case == 'live' else 0
        orbital = (row['source_orbital_records']['0'] + row['source_orbital_records']['1']
                   if case == 'predicted' else row['source_orbital_records']['0']
                   if case == 'live' else [])
    assert len(row['time_seeds']) == seed_count
    assert row['orbital_frames'] == orbital, f'{case}: UART bytes differ from existing corpus'
    assert row['configuration_writes'] == [1, 7] * (2 if case == 'predicted' else 1)
    if case == 'predicted':
        seeds = row['time_seeds']
        expected_order = [seeds[0]['frame'], *orbital[:2], seeds[1]['frame'], *orbital[2:]]
    else:
        expected_order = [seed['frame'] for seed in row['time_seeds']] + orbital
    assert row['all_aiding_frames'] == expected_order, f'{case}: UART order/count changed'
    assert row['final_session_ble_reports'] >= 2 and row['final_session_collector_reports'] >= 2
    return {
        'case': case, 'query_protocols': queries, 'time_seed_count': seed_count,
        'orbital_frames': orbital, 'source_corpus_sha256': row['source_corpus_sha256'],
        'configuration_writes': row['configuration_writes'],
        'uart_frame_count': len(row['all_aiding_frames']),
    }


def result(directory):
    label = directory.name
    assert tuple((directory / 'source.txt').read_text().splitlines()) == REVISIONS[label]
    for filename in ('source-before.status', 'source-after.status'):
        assert not (directory / filename).read_text().strip(), f'{label}: dirty tracked source'
    provenance = (directory / 'provenance.txt').read_text()
    for expected in ('nxrs_dirty=no', 'trace_only_backtrace=1', 'panic_immediate_abort=1',
                     'platform=esp32s3-qemu-tracker-coexist', 'target=xtensa-esp32s3-nuttx'):
        assert expected in provenance.splitlines(), (label, expected)
    for filename, count in (('fixture-host-tests.log', 21), ('coexist-host-tests.log', 9)):
        tests = (directory / filename).read_text()
        assert re.search(rf'Ran {count} tests? in ', tests) and re.search(r'(?m)^OK$', tests)
    aiding = (directory / 'aiding-runner.log').read_text()
    time_counts = [(case, int(queries), int(seeds)) for case, queries, seeds in re.findall(
        r'PASS: ([\w-]+): (\d+) time queries, (\d+) UART seeds;', aiding)]
    assert time_counts == [(case, *counts) for case, counts in TIME_COUNTS.items()]
    orbit_counts = [(case, int(run), protocol, int(count)) for case, run, protocol, count in re.findall(
        r'PASS: ([\w-]+), run (\d+): (NXA1|NXT1); (\d+) exact orbital frames;', aiding)]
    assert orbit_counts == [(case, *row) for case, rows in ORBIT_COUNTS.items() for row in rows]
    observations = json.loads((directory / 'aiding-observations.json').read_text())
    assert [row['case'] for row in observations] == [*TIME_COUNTS, *ORBIT_COUNTS]
    semantic = [semantic_observation(row) for row in observations]
    export = (directory / 'export-runner.log').read_text()
    metrics = [(int(high), int(gap)) for high, gap in re.findall(
        r'PASS: capture high-water (\d+)/512 samples, maximum BLE service gap (\d+) us', export)]
    assert len(metrics) == 2 and all(0 < high < 512 and 0 < gap <= 100_000 for high, gap in metrics)
    heap = re.findall(r'PASS: 3 tracker restart and BLE export cycles returned to (\d+) B free, '
                      r'largest free block (\d+) B', export)
    assert len(heap) == 1 and int(heap[0][1]) >= 20 * 1024
    assert 'PASS: scheduler asserted after a write inside the 256-byte stack margin' in export
    assert 'zero sequence gaps' in export
    assert 'one UTC mapping on BLE, USB and TLS' in export
    assert 'continuing cellular TLS' in export
    return {
        'revision': REVISIONS[label][0], 'tree': REVISIONS[label][1],
        'semantic': semantic,
        'semantic_sha256': hashlib.sha256(json.dumps(semantic, sort_keys=True).encode()).hexdigest(),
        'aiding_stack': stack_peaks(aiding), 'export_stack': stack_peaks(export),
        'export_capture_high_water': max(high for high, _ in metrics),
        'export_max_service_gap_us': max(gap for _, gap in metrics),
        'heap_free_after_three_cycles': int(heap[0][0]), 'largest_free_block': int(heap[0][1]),
        'aiding_scenario_host_seconds': {row['case']: row['scenario_host_seconds'] for row in observations},
    }


def main():
    evidence = Path(sys.argv[1])
    baseline, candidate = (result(evidence / label) for label in ('baseline', 'candidate'))
    for filename in ('fixture-inputs.sha256', 'resolved.config', 'submodules.txt'):
        assert (evidence / 'baseline' / filename).read_bytes() == (
            evidence / 'candidate' / filename).read_bytes(), f'unmatched {filename}'
    assert baseline['semantic'] == candidate['semantic'], 'UART bytes, corpus or semantic counters changed'
    comparison = {
        'passed': True, 'baseline': baseline, 'candidate': candidate,
        'scope': 'Existing 12-case / 13-session aiding corpus, plus existing full-rate export and memory safeguards.',
        'clock_comparison': 'Exact orbital bytes/order/counters; each dynamic UTC seed must pass the original independent interval oracle. Clock-dependent seed bytes are not expected to match.',
        'instrumentation': 'Existing probe feature, stack coloration/monitor/256-byte guard, existing heap recovery. Separate from uninstrumented production footprint.',
        'timing_scope': 'QEMU wall-clock continuity and service gaps. No CPU-cycle, physical UART latency, TTFF, energy or physical heap/stack qualification.',
    }
    (evidence / 'comparison.json').write_text(json.dumps(comparison, indent=2) + '\n')
    print('# Paired GNSS aiding runtime qualification\n')
    print(f"Baseline `{baseline['revision']}`; candidate `{candidate['revision']}`.\n")
    print('Both revisions passed all 12 existing aiding cases (13 tracker sessions), 21 fixture host tests, '
          '9 coexistence fixture host tests and the existing full-rate export/memory safeguards. '
          'The actual orbital UART bytes, order, query protocols, seed counts, cache day selection and '
          'receiver configuration writes match. Each dynamic UTC seed passed the unchanged source-interval oracle.\n')
    print('| Metric | Baseline | Candidate | Delta |\n| --- | ---: | ---: | ---: |')
    for key, title in (
        ('export_capture_high_water', 'BLE capture high-water (samples / 512)'),
        ('export_max_service_gap_us', 'Maximum observed BLE service gap (µs)'),
        ('heap_free_after_three_cycles', 'Free heap after three restart/export cycles (B)'),
        ('largest_free_block', 'Largest free heap block (B)'),
    ):
        before, after = baseline[key], candidate[key]
        print(f'| {title} | {before:,} | {after:,} | {after - before:+,} |')
    print('\n| Aiding task | Baseline minimum free / usable | Candidate minimum free / usable |\n'
          '| --- | ---: | ---: |')
    for name in baseline['aiding_stack']:
        rows = [side['aiding_stack'][name] for side in (baseline, candidate)]
        formatted = [f"{row['free']:,} / {row['capacity']:,} B ({row['free_percent']:.1f}%)" for row in rows]
        print(f'| {name} | {formatted[0]} | {formatted[1]} |')
    warnings = [(label, group, name, row['free_percent']) for label, side in (
        ('baseline', baseline), ('candidate', candidate)) for group in ('aiding_stack', 'export_stack')
        for name, row in side[group].items() if row['free_percent'] < 20]
    print('\nExisting gates: stack free ≥15% (warn below 20%), BLE service gap ≤100,000 µs, '
          'capture high-water <512, zero sequence gaps, three stable heap recovery cycles, '
          'largest free block ≥20 KiB and detected deliberate stack-guard corruption. '
          'Budgets come from the pinned `tests/nuttx-std/tracker-sim/coexist.py`.\n')
    if warnings:
        print('Stack warnings: ' + ', '.join(f'{label}/{group}/{name}: {value:.1f}%'
                                            for label, group, name, value in warnings) + '.\n')
    print('This uses the existing probe-enabled QEMU fixture with the same release panic settings '
          '(`--trace-only-backtrace --panic-immediate-abort`) on both revisions. '
          'Runtime counters and touched stacks are separate from the uninstrumented production footprint. '
          'Host elapsed time and emulated service gaps do not establish physical device latency or receiver TTFF.')


if __name__ == '__main__':
    main()
