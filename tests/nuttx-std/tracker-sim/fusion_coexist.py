#!/usr/bin/env python3
"""Run a measured GNSS outage at the original rate with BLE and PPP/TLS active."""
import argparse
from bisect import bisect_right
import asyncio
from dataclasses import asdict
import hashlib
import json
import math
from pathlib import Path
import re
import struct
import tempfile

from coexist import (
    CELLULAR_INTERVAL_S, COLLECTOR, EXPORT_RETENTION_MS, CATCH_UP_MS,
    EXPORT_BURST_RECORDS, INTERVAL_MS, HEAP_SAMPLE_COUNT, Scenario,
    ESTABLISHED_ALLOCATION_FREE_WORKERS,
    authenticated_link, start_stack_monitor, stop_stack_monitor, tracker_exit,
    validate_active_heaps, validate_tracker_heap_cycles,
)
from dashboard import run, wait_until
from fusion_playback import START, validate
from upload import collector, network


class Recording:
    def __init__(self, metadata, path):
        self.metadata = metadata
        binary = path.read_bytes()
        assert hashlib.sha256(binary).hexdigest() == metadata['output']['sha256']
        assert len(binary) == metadata['output']['bytes']
        header = metadata['output']['header_bytes']
        imu_count = metadata['streams']['imu']['rows']
        gnss_offset = header + imu_count * metadata['output']['imu_record_bytes']
        imus = list(struct.iter_unpack('<I6f', binary[header:gnss_offset]))
        gnss = list(struct.iter_unpack('<I3d9f', binary[gnss_offset:]))
        assert len(gnss) == metadata['streams']['gnss']['rows']
        self.rows = (imus, imus, gnss)
        self.counts = [len(rows) for rows in self.rows]
        self.duration = metadata['time']['duration_us']
        # Source retirement at EOF intentionally invalidates active BLE
        # capture. End the export window with two admitted stall budgets
        # remaining, then verify all estimator inputs through actual EOF.
        self.export_end = self.duration - 2 * EXPORT_RETENTION_MS * 1000
        self.export_counts = [bisect_right(rows, self.export_end, key=lambda row: row[0])
                              for rows in self.rows]
        gap = max(metadata['gnss_gaps'], key=lambda row: row['gap_us'])
        self.outage = (gap['previous_relative_us'], gap['next_relative_us'])
        assert self.export_end > self.outage[1], 'recording must continue after the GNSS outage'
        # Same admitted retention contract used by Motion Tracker; playback
        # resolves its measured IMU period instead of an exact 100 Hz rate.
        period = metadata['time']['imu_period_us']
        rate = (10**9 + period - 1) // period
        self.capacity = 2 * math.ceil(rate * EXPORT_RETENTION_MS / 1_000_000) + 18 + EXPORT_BURST_RECORDS

    def check(self, capture, source, sequence, tick, utc, values):
        assert 1 <= source <= 3 and 1 <= sequence <= self.counts[source - 1], (source, sequence)
        offset, *raw = self.rows[source - 1][sequence - 1]
        assert tick == (capture + offset) // 1000, (source, sequence, tick, capture, offset)
        assert utc is None, 'recorded drive has no UTC clock'
        # IMU export has acceleration first; the recording has rotation first.
        expected = (*raw[3:6], *raw[:3]) if source != 3 else (
            raw[0], raw[1], math.hypot(raw[3], raw[4]))
        assert all(math.isclose(value, measured, rel_tol=1e-6, abs_tol=1e-6)
                   for value, measured in zip(values, expected, strict=True)), (source, sequence, values, expected)


class Export:
    def __init__(self, recording, capture):
        self.recording = recording
        self.capture = capture
        self.first = [None] * 3
        self.latest = [None] * 3
        self.count = [0] * 3
        self.max_lag = [0] * 3
        self.dashboard = []
        self.stale_dashboard = False

    def batch(self, record):
        for source, seq, tick, utc, values in record:
            index = source - 1
            self.recording.check(self.capture, source, seq, tick, utc, values)
            previous = self.latest[index]
            if previous is None:
                self.first[index] = seq
            else:
                assert seq == previous[0] + 1, (source, seq, previous)
            self.latest[index] = (seq, tick)
            self.count[index] += 1

    def lag(self, snapshot, limit=EXPORT_RETENTION_MS):
        for index, (source, exported) in enumerate(zip(
                [*snapshot['imu'], snapshot['gnss']], self.latest, strict=True)):
            if source['state'] != 'live' or exported is None:
                continue
            rows = self.recording.rows[index]
            if exported[0] >= len(rows):
                continue
            # Sequence numbers are one-based. Measure the age of the first pending
            # recorded sample, including when the previous fix preceded a GNSS outage.
            pending_ms = (self.capture + rows[exported[0]][0]) // 1000
            lag = max(0, source['received_ms'] - pending_ms)
            assert lag <= limit, f'source {index}: BLE lag {lag} ms exceeds {limit}'
            self.max_lag[index] = max(self.max_lag[index], lag)

    def complete(self):
        return all(last is not None and last[0] >= expected
                   for last, expected in zip(self.latest, self.recording.export_counts, strict=True))

    def result(self):
        assert self.complete(), 'incomplete BLE export'
        for first, last, count in zip(self.first, self.latest, self.count, strict=True):
            assert count == last[0] - first + 1
        start, end = self.recording.outage
        assert all(self.recording.rows[index][first - 1][0] < start
                   for index, first in enumerate(self.first)), 'BLE did not cover pre-outage data'
        assert self.stale_dashboard, 'phone dashboard never observed GNSS stale'
        assert self.dashboard and self.dashboard[-1] > end, 'phone dashboard did not recover'
        return {'first_sequences': self.first, 'last_sequences': [row[0] for row in self.latest],
                'counts': self.count, 'max_lag_ms': self.max_lag,
                'required_end_sequences': self.recording.export_counts,
                'export_cutoff_relative_us': self.recording.export_end}


class FusionScenario(Scenario):
    def __init__(self, server, pin, ethernet, recording, receipt):
        super().__init__(server, pin, ethernet)
        self.recording = recording
        self.receipt = receipt

    def check_collector_frame(self, sample):
        if sample['imu'] != ['live', 'live']:
            return False
        fix = sample['gnss']
        if fix['state'] == 'live':
            assert 1 <= fix['seq'] <= self.recording.counts[2], fix
            _, lat, lon, _, north, east, *_ = self.recording.rows[2][fix['seq'] - 1]
            assert abs(fix['lat_deg'] - lat) < 1e-6 and abs(fix['lon_deg'] - lon) < 1e-6, fix
            assert math.isclose(fix['speed_mps'], math.hypot(north, east), rel_tol=1e-6, abs_tol=1e-6)
        else:
            assert fix['state'] == 'stale', fix
        return True

    async def start_lifetime(self, guest, panel, phone, frames, previous_key):
        await start_stack_monitor(guest)
        offset = len(guest.buffer)
        previous_connections = self.tls_connections.copy()
        guest.publish_fix = False
        guest.command(
            f'motion_tracker --frames {frames} --interval-ms {INTERVAL_MS} --stream-usb --ble '
            f'--cellular-apn nxrs.test --collector {COLLECTOR}:{self.stamp.port} --collector-pin {self.pin} '
            f'--cellular-report-secs {CELLULAR_INTERVAL_S}')

        def captures():
            complete_lines = guest.buffer[offset:].rpartition(b'\n')[0]
            return START.findall(complete_lines.decode(errors='replace'))

        await wait_until(lambda: len(captures()) == 2, 'both playback devices started', timeout=15)
        starts = captures()
        assert starts[0][1:] == starts[1][1:], starts
        capture = int(starts[0][1])

        def collector_ready():
            self.collector_live(0)
            return next((number for number in self.tls_connections - previous_connections
                         if number in self.collector_samples
                         and self.collector_samples[number]['imu1_received_ms'] is not None), None)

        key = await panel.pairing_key(previous=previous_key)
        await wait_until(collector_ready, 'collector initially authenticated', timeout=15)
        number = collector_ready()
        connection, stream, disconnected = await authenticated_link(phone, key)
        capabilities = await asyncio.wait_for(stream.sample(), 5)
        assert capabilities['export_version'] >= 2 and stream.scales == (None, None), capabilities
        # Float v3 is required for the measured playback device. The separate
        # BMI270 test qualifies compact counts at 4.8–5.5 kB/s.
        guest.ble_link.notification_rate = 8_000
        stream.tls.write(b'NXRS\x03')
        await stream.flush()
        return offset, capture, key, connection, stream, disconnected, number

    async def read_export(self, guest, stream, disconnected, export, stop):
        while not stop():
            record = await asyncio.wait_for(stream.export_record(), 15)
            assert not disconnected.is_set(), 'BLE disconnected during playback'
            if isinstance(record, dict):
                if all(source['state'] == 'live' for source in record['imu']):
                    tick = record['imu'][0]['received_ms'] * 1000 - export.capture
                    if record['gnss']['state'] == 'stale':
                        start, end = self.recording.outage
                        if start < tick < end:
                            export.stale_dashboard = True
                    if record['gnss']['state'] == 'live':
                        export.dashboard.append(tick)
            else:
                export.batch(record[0])
            if guest.samples:
                export.lag(guest.samples[-1])

    async def warmup(self, guest, panel, phone):
        offset, capture, key, connection, stream, disconnected, _ = await self.start_lifetime(
            guest, panel, phone, 48, None)
        export = Export(self.recording, capture)
        await self.read_export(guest, stream, disconnected, export, lambda: min(export.count[:2]) >= 300)
        await self.disconnect_export(guest, connection, self.recording.capacity)
        guest.ble_link.notification_rate = 0
        await tracker_exit(guest, offset, 48, 35)
        self.stack_peaks(guest, offset, 'warmup')
        await stop_stack_monitor(guest)
        return key, await self.joined_heap(guest, 'warmup')

    async def exercise(self, guest, panel, phone, args):
        await guest.wait_text(b'nsh>')
        before = await self.joined_heap(guest, 'before')
        allocation_before = await self.allocation_sample(panel, 'before-playback')
        previous_key, warm = await self.warmup(guest, panel, phone)
        if allocation_before is not None:
            allocation_warm = await self.allocation_sample(panel, 'warmup-joined')
            self.allocation_window('warmup-lifetime', allocation_before, allocation_warm)
        frames = math.ceil(self.recording.duration / (INTERVAL_MS * 1000)) + 20
        offset, capture, _, connection, stream, disconnected, number = await self.start_lifetime(
            guest, panel, phone, frames, previous_key)
        export = Export(self.recording, capture)
        start, end = self.recording.outage
        allocation_start = await self.allocation_sample(panel, 'playback-connected')
        if allocation_before is not None:
            self.allocation_window('playback-startup', allocation_warm, allocation_start)

        def source_time():
            sample = guest.samples[-1]['imu'][0]
            return sample.get('timestamp_us', capture) - capture

        phases = (
            ('before-outage', start - 20_000_000, (0, 1, 2), False),
            ('during-outage', start + 8_000_000, (0, 1), True),
            ('after-outage', end + 10_000_000, (0, 1, 2), False),
        )

        async def reconnects():
            nonlocal number
            for label, deadline, sources, tcp_timeout in phases:
                await wait_until(lambda: source_time() >= deadline and all(export.latest),
                                 f'{label} source progress', timeout=args.timeout)
                if label == 'during-outage':
                    assert guest.samples[-1]['gnss']['state'] == 'stale'
                guest.ble_link.notifications_to_drop = 2
                number = await self.reconnect_export(
                    guest, panel, export.latest, export.count, number, 1, label,
                    sources=sources, force_dial_timeout=tcp_timeout)
                assert not guest.ble_link.notifications_to_drop
                if label == 'before-outage':
                    assert source_time() < start, 'first reconnect did not finish before GNSS loss'
                elif label == 'during-outage':
                    assert source_time() < end, 'second reconnect did not finish during GNSS loss'
                    assert self.collector_samples[number]['gnss']['state'] == 'stale'
                else:
                    assert self.collector_samples[number]['gnss']['state'] == 'live'
            assert self.collector_live(number)

        try:
            async with asyncio.TaskGroup() as tasks:
                tasks.create_task(reconnects())
                await self.read_export(guest, stream, disconnected, export, export.complete)
        finally:
            self.resources['export_progress'] = {'first': export.first, 'latest': export.latest,
                                                 'count': export.count, 'max_lag_ms': export.max_lag}

        result = export.result()
        export.lag(guest.samples[-1], CATCH_UP_MS)
        assert stream.out_of_order > 0, 'no BLE packet loss was exercised'
        self.resources['export'] = result
        if allocation_start is not None:
            allocation_end = await self.allocation_sample(panel, 'playback-export-complete')
            self.allocation_window('playback-through-outage-and-reconnects', allocation_start,
                                   allocation_end, zero_workers=ESTABLISHED_ALLOCATION_FREE_WORKERS)
            capacity = await panel.memory.word('TLS_RECONNECT_ARENA_BYTES')
            peak = await panel.memory.word('TLS_RECONNECT_ARENA_PEAK')
            assert 0 < peak <= capacity, f'invalid TLS arena usage {peak}/{capacity}'
            live = await panel.memory.word('TLS_RECONNECT_ARENA_LIVE')
            self.resources['tls_reconnect_arena'] = {'bytes': capacity, 'peak': peak, 'live': live}
            print(f'TLS reconnect arena: peak {peak}/{capacity} bytes', flush=True)
            # Each reconnect ends with an authenticated collector and continued BLE export.
            # Check all connected time between these explicitly observed recovery windows.
            snapshots = self.resources['allocations']['snapshots']
            connected = allocation_start
            for label, *_ in phases:
                before_loss = snapshots[f'{label}-before-{HEAP_SAMPLE_COUNT - 1}']
                self.allocation_window(f'connected-until-{label}', connected, before_loss,
                                       zero_workers=ESTABLISHED_ALLOCATION_FREE_WORKERS)
                connected = snapshots[f'{label}-recovered-1-0']
            self.allocation_window('connected-until-complete', connected, allocation_end,
                                   zero_workers=ESTABLISHED_ALLOCATION_FREE_WORKERS)
        result['capture'] = await self.disconnect_export(guest, connection, self.recording.capacity)
        guest.ble_link.notification_rate = 0
        await guest.wait_text(b'\nnsh>', offset, args.timeout)
        status_offset = len(guest.buffer)
        guest.command('echo playback-exit:$?')
        await guest.wait_text(b'\nnsh>', status_offset)
        assert re.search(rb'\nplayback-exit:[01]\n', guest.buffer[status_offset:]), 'unexpected playback exit'
        text = guest.buffer[offset:status_offset].decode(errors='replace')
        assert not re.search(r'queue drops:|inbox overflow', text), 'dropped sensor inputs'
        self.resources['navigation'] = validate(self.recording.metadata, text, self.receipt)
        for lane in self.resources['navigation']['lanes']:
            assert lane['terminal_sequences'] == [self.recording.counts[lane['imu'] - 1],
                                                  self.recording.counts[2]], 'missing complete lane EOF'
        self.stack_peaks(guest, offset, 'playback')
        await stop_stack_monitor(guest)
        joined = await self.joined_heap(guest, 'playback')
        if allocation_start is not None:
            live = await panel.memory.word('TLS_RECONNECT_ARENA_LIVE')
            assert live == 0, f'TLS arena retained {live} bytes after the identity retired'
            self.resources['tls_reconnect_arena']['retired_live'] = live
            allocation_joined = await self.allocation_sample(panel, 'playback-joined')
            self.allocation_window('playback-retirement', allocation_end, allocation_joined)
        validate_tracker_heap_cycles(before, warm, [joined])
        active = self.resources['active']
        validate_active_heaps(active['before-outage-recovered-1'], [
            active['during-outage-recovered-1'], active['after-outage-recovered-1']])
        print('PASS: both initialized estimators traversed the recorded outage with '
              'full-rate BLE, three PPP/TLS reconnects and no dropped inputs', flush=True)
        print(json.dumps(result), flush=True)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('image', type=Path)
    parser.add_argument('--recording', type=Path, required=True)
    parser.add_argument('--allocation-check', action='store_true',
                        help='require diagnostic native allocation counters')
    parser.add_argument('--qemu', required=True)
    parser.add_argument('--qemu-data')
    parser.add_argument('--network-qemu', required=True)
    parser.add_argument('--nm', default='xtensa-esp32s3-elf-nm')
    parser.add_argument('--timeout', type=float, default=360)
    parser.add_argument('--log', type=Path, required=True)
    args = parser.parse_args()
    args.wall_clock = True
    if args.allocation_check:
        args.memory_symbols = ('TLS_RECONNECT_ARENA_BYTES', 'TLS_RECONNECT_ARENA_PEAK', 'TLS_RECONNECT_ARENA_LIVE')
    metadata = json.loads(args.recording.with_suffix('.json').read_text())
    receipt = json.loads((args.image.parent.parent / 'resolved-profile.json').read_text())
    recording = Recording(metadata, args.recording)
    args.log.parent.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(prefix='nxrs-fusion-coexist-', dir='/tmp') as folder:
        directory = Path(folder)
        with collector(directory, close_first=False, idle_timeout=15) as (server, pin), network(
                directory, args.network_qemu, server.server_address[1]) as ethernet, args.log.open('wb') as log:
            scenario = FusionScenario(server, pin, ethernet, recording, receipt)
            scenario.require_allocations = args.allocation_check
            try:
                asyncio.run(run(args, log, scenario.exercise, scenario.attach))
            finally:
                args.log.with_suffix('.resources.json').write_text(
                    json.dumps(scenario.resources, default=asdict, indent=2) + '\n')


if __name__ == '__main__':
    main()
