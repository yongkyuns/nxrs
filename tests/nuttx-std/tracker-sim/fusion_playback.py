#!/usr/bin/env python3
"""Check one complete recorded run of the production navigation workers.

Inputs are the exporter sidecar, build receipt and decoded RAM-log text. This checks
delivery and estimator progress, not navigation accuracy or physical timing.
"""
from dataclasses import asdict
import argparse
import hashlib
import json
from pathlib import Path
import re
import sys

from stack_headroom import check_stack_headroom

sys.path.append(str(Path(__file__).resolve().parents[2] / 'host'))
from test_nuttx_memory import parse_meminfo


START = re.compile(
    r'\bplayback id=([\w-]+) capture_us=(\d+) duration_us=(\d+) '
    r'imu_records=(\d+) gnss_records=(\d+)')
LANE = re.compile(
    r'\bIMU ([12]) (\w+), fresh=(true|false), usable=(true|false), '
    r'tilt=(true|false), yaw=(true|false), t_us=(None|Some\(\d+\)), '
    r'seq=(\d+)/(\d+), gaps=(\d+), rejected=(\d+)/(\d+), issue=([^\n]+)')
STOP = re.compile(
    r'\bstopped inputs=(\d+) outputs=(\d+) continuity_resets=(\d+)')
FATAL = re.compile(r'\b(?:PANIC|panicked at|Assertion failed|Unhandled debug cause)\b')
RESOURCE_MARKER = re.compile(r'(?m)^NXRS_PLAYBACK_HEAP (before|active|after)\s*$')
LOG_INTERVAL_US = 1_000_000


def validate(metadata, text, receipt):
    assert receipt['version'] == 1, 'unsupported build receipt'
    aliases = receipt['graph']['aliases']
    configured = [aliases['imu']]
    if 'imu_secondary' in aliases:
        configured.append(aliases['imu_secondary'])
    devices = set(configured)
    assert len(devices) == len(configured), 'build does not configure distinct IMU devices'
    recording_name = Path(receipt['data']['playback']['dataset']).name
    assert recording_name == metadata['output']['path'], 'build selects a different recording file'
    matching_inputs = [row for row in receipt['dependencies']
                       if Path(row['path']).name == recording_name
                       and row['sha256'] == metadata['output']['sha256']]
    assert len(matching_inputs) == 1, 'recording digest does not match the build receipt'
    return validate_recorded(metadata, text, devices)


def validate_recorded(metadata, text, devices):
    text = text.replace('\r', '')
    assert not FATAL.search(text), 'fatal diagnostic in playback transcript'
    assert metadata['schema'] == 'nxrs-sensor-playback-v1', 'wrong playback metadata schema'
    identity = metadata['dataset_id']
    duration = metadata['time']['duration_us']
    imu_records = metadata['streams']['imu']['rows']
    gnss_records = metadata['streams']['gnss']['rows']
    imu_count = len(devices)
    assert imu_count in (1, 2), 'invalid configured estimator count'
    starts = START.findall(text)
    assert len(starts) == imu_count and {row[0] for row in starts} == devices, (
        'missing startup report from a configured IMU device')
    assert len({row[1:] for row in starts}) == 1, 'conflicting playback capture clocks'
    _, capture, logged_duration, logged_imu, logged_gnss = starts[0]
    capture = int(capture)
    assert (int(logged_duration), int(logged_imu), int(logged_gnss)) == (
        duration, imu_records, gnss_records), 'runtime recording does not match metadata'

    stops = STOP.findall(text)
    assert len(stops) == 1, 'need exactly one joined fusion shutdown summary'
    inputs, outputs, resets = map(int, stops[0])
    assert inputs == imu_count * imu_records + gnss_records, 'incomplete playback input delivery'
    assert outputs > 0, 'fusion produced no snapshots'
    assert resets == 0, 'fusion input continuity reset'

    gaps = metadata['gnss_gaps']
    assert gaps, 'recording has no GNSS outage to qualify'
    gap = max(gaps, key=lambda row: row['gap_us'])
    outage_start = capture + gap['previous_relative_us']
    outage_end = capture + gap['next_relative_us']
    assert outage_end - outage_start > 3 * LOG_INTERVAL_US, 'GNSS outage is too short for reporting'
    by_lane = {lane: [] for lane in range(1, imu_count + 1)}
    terminal = {}
    for row in LANE.findall(text):
        lane, state, fresh, usable, tilt, yaw, stamp, imu_seq, gnss_seq, lost, bad_imu, bad_gnss, issue = row
        lane, imu_seq, gnss_seq = int(lane), int(imu_seq), int(gnss_seq)
        assert lane in by_lane, f'IMU {lane}: unexpected estimator report'
        assert int(bad_imu) == int(bad_gnss) == 0, f'IMU {lane}: rejected input'
        assert issue in ('None', 'Some(SourceFailed)'), f'IMU {lane}: estimator issue {issue}'
        if issue == 'Some(SourceFailed)':
            # A complete recording ends through the HAL's existing EOF path.
            # Exact terminal counts above are still required; premature EOF fails.
            assert int(lost) <= 1, f'IMU {lane}: discontinuity before recording ended'
            terminal[lane] = [imu_seq, gnss_seq]
            continue
        assert int(lost) == 0, f'IMU {lane}: input discontinuity'
        timestamp = None if stamp == 'None' else int(stamp[5:-1])
        by_lane[lane].append({
            'state': state, 'time_us': timestamp, 'imu': imu_seq, 'gnss': gnss_seq,
            'fresh': fresh == 'true',
            'ready': usable == tilt == yaw == 'true',
        })

    lanes = []
    for lane, rows in by_lane.items():
        assert rows, f'IMU {lane}: no estimator reports'
        if lane in terminal:
            assert terminal[lane] == [imu_records, gnss_records], (
                f'IMU {lane}: incomplete terminal input sequences')
        for previous, current in zip(rows, rows[1:]):
            assert current['imu'] >= previous['imu'] and current['gnss'] >= previous['gnss'], (
                f'IMU {lane}: estimator sequence moved backwards')
        poses = [row for row in rows if row['time_us'] is not None]
        assert len(poses) >= 3, f'IMU {lane}: no initialized solution progress'
        assert all(left['time_us'] <= right['time_us'] for left, right in zip(poses, poses[1:])), (
            f'IMU {lane}: solution time moved backwards')
        assert all(capture <= row['time_us'] <= capture + duration for row in poses), (
            f'IMU {lane}: solution is outside this playback clock')
        before = [row for row in poses if row['fresh'] and row['ready'] and row['time_us'] < outage_start]
        during = [row for row in poses if row['fresh']
                  and outage_start + LOG_INTERVAL_US < row['time_us'] < outage_end - LOG_INTERVAL_US]
        after = [row for row in poses if row['fresh'] and row['ready'] and row['time_us'] > outage_end]
        assert before and after, f'IMU {lane}: no usable solution before and after GNSS outage'
        assert len(during) >= 2 and during[-1]['time_us'] > during[0]['time_us'] and (
            during[-1]['imu'] > during[0]['imu']), f'IMU {lane}: no IMU-driven progress during GNSS outage'
        assert during[0]['gnss'] > 0 and len({row['gnss'] for row in during}) == 1, (
            f'IMU {lane}: GNSS did not remain paused during its recorded outage')
        assert after[-1]['gnss'] > during[-1]['gnss'], f'IMU {lane}: GNSS did not resume'
        assert poses[-1]['fresh'] and poses[-1]['time_us'] >= capture + duration - 2 * LOG_INTERVAL_US, (
            f'IMU {lane}: solution did not advance to the end of playback')
        lanes.append({'imu': lane, 'reports': len(rows), 'initialized_reports': len(poses),
                      'first_pose_us': poses[0]['time_us'], 'last_pose_us': poses[-1]['time_us'],
                      'last_imu_sequence': rows[-1]['imu'], 'last_gnss_sequence': rows[-1]['gnss'],
                      'outage_pose_reports': len(during),
                      'terminal_sequences': terminal.get(lane)})
    return {'dataset_id': identity, 'device_ids': sorted(devices),
            'capture_us': capture, 'duration_us': duration,
            'inputs': inputs, 'outputs': outputs,
            'continuity_resets': resets, 'lanes': lanes,
            'outage_relative_us': [gap['previous_relative_us'], gap['next_relative_us']]}


def resources(console, imu_count=2, owner="motion_tracker"):
    """Retain target stack peaks and heap observations; no CPU or leak claim."""
    console = console.replace('\r', '')
    assert not FATAL.search(console), 'fatal diagnostic in console transcript'
    stacks = check_stack_headroom(console.encode(), {
        owner: 1, 'fusion-service': 1, 'imu-acquire': imu_count, 'gnss-acquire': 1,
    })
    markers = list(RESOURCE_MARKER.finditer(console))
    heaps = {}
    for index, marker in enumerate(markers):
        end = markers[index + 1].start() if index + 1 < len(markers) else len(console)
        phase = marker.group(1)
        assert phase not in heaps, f'duplicate {phase} heap observation'
        heaps[phase] = {name: asdict(row) for name, row in parse_meminfo(console[marker.end():end]).items()}
    assert set(heaps) == {'before', 'active', 'after'}, 'missing before/active/after heap observation'
    assert set(heaps['before']) == set(heaps['active']) == set(heaps['after']), 'heap inventory changed'
    return {'stack_peaks': stacks, 'heaps': heaps,
            'cpu_timing': 'requires separate scheduler-trace review',
            'restart_reclamation': 'requires existing repeated-cycle check'}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--metadata', type=Path, required=True, help='exporter JSON sidecar')
    parser.add_argument('--receipt', type=Path, required=True, help='build resolved-profile.json')
    parser.add_argument('--log', type=Path, required=True, help='decoded production RAM-log text')
    parser.add_argument('--target', choices=['host', 'nuttx-qemu', 'cores3', 'pico2w'], required=True)
    parser.add_argument('--console', type=Path, help='NuttX stack-monitor and marked heap transcript')
    parser.add_argument('--report', type=Path, required=True)
    args = parser.parse_args()
    try:
        metadata = json.loads(args.metadata.read_text())
        result = validate(metadata, args.log.read_text(), json.loads(args.receipt.read_text()))
        result['target'] = args.target
        result['recording_sha256'] = metadata['output']['sha256']
        result['metadata_sha256'] = hashlib.sha256(args.metadata.read_bytes()).hexdigest()
        result['build_receipt_sha256'] = hashlib.sha256(args.receipt.read_bytes()).hexdigest()
        result['runtime_log_sha256'] = hashlib.sha256(args.log.read_bytes()).hexdigest()
        if args.target != 'host':
            assert args.console is not None, 'NuttX qualification needs --console resource observations'
        result['resources'] = resources(args.console.read_text(), len(result['lanes'])) if args.console else None
        args.report.write_text(json.dumps(result, indent=2) + '\n')
    except (AssertionError, KeyError, ValueError, OSError) as error:
        parser.exit(1, f'FAIL: {error}\n')
    print(f'PASS: {args.target} recorded estimator progress and GNSS outage/recovery')
    print('CPU timing, repeated restart reclamation and navigation accuracy require separate evidence.')


if __name__ == '__main__':
    main()
