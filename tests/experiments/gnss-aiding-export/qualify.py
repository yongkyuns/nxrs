#!/usr/bin/env python3
"""Qualify both GNSS-body/export allocation orders with the existing export oracle.

Target execution belongs in remote CI. Native heap samples run in the existing
touch task; they are instrumented observations, not allocation ownership traces
or physical timing bounds. The artifact is synthetic admission/scan stress.
"""
import argparse
import asyncio
from dataclasses import asdict
import hashlib
import importlib.util
import json
from pathlib import Path
import re
import struct
import sys
import tempfile
import threading
import time

ROOT = Path(__file__).resolve().parents[3]
sys.path.insert(0, str(ROOT / 'tests/nuttx-std/tracker-sim'))
spec = importlib.util.spec_from_file_location(
    'gnss_aiding_memory', ROOT / 'tests/experiments/gnss-aiding-memory/qualify.py')
memory = importlib.util.module_from_spec(spec)
spec.loader.exec_module(memory)

from sensors import check_fix, ubx
from time_aiding import (ArtifactSource, TimeReceive, check_seed, orbital_fixture,
                        tracker_command, write_tcp_trace)
from upload import collector, is_live, network

CANDIDATE_LIMIT = 45_056
GENERIC_LIMIT = 65_536
CASES = ('aiding-first', 'export-first', 'oversize')
FRAMES = 180
EXPORT_SAMPLES = 6_000
EXPORT_METRICS = re.compile(
    rb'motion-tracker BLE export: high_water=(\d+) samples max_service_gap=(\d+) us\n')


def maximum_live(limit):
    """Eight distinct ephemerides plus valid, skipped initial-time padding."""
    assert 0 < limit <= GENERIC_LIMIT
    original, _ = orbital_fixture(False)
    records = []
    for sv in range(1, 9):
        payload = bytearray(68)
        payload[0], payload[2] = 1, sv
        struct.pack_into('<HH', payload, 8, 256 + sv, 21_600)
        struct.pack_into('<H', payload, 40, 21_600)
        payload[42:68] = bytes((sv + index) % 256 for index in range(26))
        records.append(ubx(0x13, 0, payload))
    padding, remainder = divmod(limit - sum(map(len, records)), 32)
    assert padding > 0 and remainder == 0, 'bound cannot hold the exact fixture ledger'
    body = original[:32] * padding + b''.join(records)
    assert len(body) == limit
    return body, {0: records}


class Source(memory.HeldSource):
    def __init__(self, case, limit):
        # Reuse bounded writes/gates without the older fixed-64-KiB builder.
        ArtifactSource.__init__(self, 'artifact-oversize' if case == 'oversize' else 'live',
                                artifact_limit=limit)
        self.body, self.records = maximum_live(limit)
        self.before_header = threading.Event()
        self.header_release = threading.Event()
        self.first_chunk_sent = threading.Event()
        self.body_release = threading.Event()


def check_uart(source, gnss, *, rejected=False):
    if rejected:
        assert not gnss.aiding_frames, 'rejected artifact reached the receiver UART'
        return
    assert len(gnss.time_aids) == 1, gnss.time_aids
    seed = gnss.time_aids[0]
    check_seed(seed, source.queries[0], max_accuracy_ns=48_000_000_000)
    expected = source.records[0]
    assert [row['frame'] for row in gnss.orbit_aids] == expected
    assert gnss.aiding_frames == [seed['frame'], *expected]
    assert seed['frame'] != source.body[:32], 'captured initial time was replayed'


def check_rejection(console, disconnected, admitted):
    assert disconnected, 'export allocation failure did not retire BLE'
    assert not admitted, 'baseline unexpectedly admitted capture'
    assert b'motion-tracker BLE session ended: out of memory' in console, (
        'baseline failed without the expected capture allocation error')


class ExportScenario:
    def __init__(self, links, source, case, result, expect_rejection):
        self.links, self.source, self.case, self.result = links, source, case, result
        self.expect_rejection = expect_rejection
        self.secure = set()
        self.closed = []
        self.collector_connection = None
        self.collector_frames = 0
        self.export_task = None
        # Exactly one observer drains the shared server event queue. Existing
        # export/credit-hold checks call this same observer through Links.
        links.collector_live = self.collector_live

    def collector_live(self, connection=1):
        assert connection == 1, 'export helper uses one logical collector'
        while not self.links.server.events.empty():
            number, event, value = self.links.server.events.get_nowait()
            if event == 'secure':
                self.secure.add(number)
            elif event in ('closed', 'finished'):
                self.secure.discard(number)
                self.closed.append((number, value))
                if number == self.collector_connection:
                    self.links.collector_closures.append((number, value))
            elif event == 'frame':
                if self.collector_connection is None:
                    self.collector_connection = number
                assert number == self.collector_connection, 'collector connection identity changed'
                assert all(row['connection'] != number for row in self.source.queries)
                if is_live(value[1]):
                    check_fix(value[1])
                    # Arrival order assigns physical connection IDs. The old
                    # export helper's key 1 names its sole logical collector.
                    self.links.collector_samples[1] = value[1]
                    self.collector_frames += 1
            elif event == 'invalid':
                raise AssertionError(f'fixture protocol failure: {value}')
        return self.collector_connection in self.secure and 1 in self.links.collector_samples

    def poll(self):
        self.collector_live()
        if self.export_task is not None and self.export_task.done() and not self.expect_rejection:
            self.export_task.result()
        return True

    async def until(self, predicate, label, timeout=10):
        from dashboard import wait_until
        await wait_until(lambda: self.poll() and predicate(), label, timeout)

    def held_connections(self, disconnected):
        self.poll()
        query, = self.source.queries
        assert query['connection'] != self.collector_connection
        assert {self.collector_connection, query['connection']} <= self.secure
        assert query['sent_ns'] is None, 'body was not held at the observation'
        assert not disconnected.is_set(), 'BLE retired during simultaneous allocation'
        assert not self.links.collector_closures

    async def admit_body(self, panel, before):
        self.result['phase'] = 'admitting artifact body'
        self.source.header_release.set()
        await self.until(self.source.first_chunk_sent.is_set, 'first bounded artifact chunk', 3)
        async with asyncio.timeout(4):
            while True:
                self.poll()
                held = await memory.heap_snapshot(panel)
                self.result['last_body_probe'] = asdict(held)
                assert held.total == before.total
                if held.used - before.used >= self.source.artifact_limit:
                    self.result['body_used_delta'] = held.used - before.used
                    self.result['body_admitted_ns'] = time.monotonic_ns()
                    return held
                await asyncio.sleep(0.02)

    async def exercise(self, guest, panel, phone, args):
        from coexist import authenticated_link, check_stack_headroom, read_heap, start_stack_monitor

        result, source = self.result, self.source
        progress = asyncio.Event()
        connection = None
        started = time.monotonic_ns()
        original_hold = self.links.hold_acl_credits
        result['credit_holds'] = []

        async def timed_hold(guest, individual=False):
            sample = {'individual': individual, 'started_ns': time.monotonic_ns(), 'passed': False}
            result['credit_holds'].append(sample)
            try:
                await original_hold(guest, individual=individual)
                sample['passed'] = True
            finally:
                sample['finished_ns'] = time.monotonic_ns()

        self.links.hold_acl_credits = timed_hold
        result['phase'] = 'starting tracker'
        await guest.wait_text(b'nsh>')
        result['before_start'] = {name: asdict(row) for name, row in (await read_heap(guest)).items()}
        await start_stack_monitor(guest)
        offset = len(guest.buffer)
        guest.moving_fix = {}  # Preserve the existing live GNSS/UTC export oracle.
        guest.command(tracker_command(FRAMES, self.links.stamp.port, self.links.pin,
                                      self.links.pin, 'live'))
        try:
            key = await panel.pairing_key()
            result['phase'] = 'waiting for collector and aiding request'
            await self.until(lambda: self.collector_frames >= 2 and source.queries,
                             'collector progress and authenticated NXA1 request')
            # Pair after receiver UTC is established, so export_window receives
            # its ordinary live capabilities rather than queued startup rows.
            result['phase'] = 'pairing BLE'
            connection, stream, disconnected = await authenticated_link(phone, key)

            def start_export():
                result['phase'] = 'requesting export'
                result['export_window_started_ns'] = time.monotonic_ns()
                self.export_task = asyncio.create_task(self.links.export_window(
                    guest, stream, EXPORT_SAMPLES, None, disconnected, admitted=progress))

            async def admitted_export():
                result['phase'] = 'waiting for validated export admission'
                await self.until(progress.is_set, 'validated export admission', 5)
                result['export_admitted_ns'] = time.monotonic_ns()
                assert not disconnected.is_set()

            if self.case == 'oversize':
                start_export()
                await admitted_export()
                result['export_before_header'] = asdict(await memory.heap_snapshot(panel))
                source.release.set()
                result['phase'] = 'waiting for oversized-header rejection'
                await self.until(lambda: b'motion-tracker relay: invalid data' in guest.buffer[offset:],
                                 'oversized header rejected by the target')
            else:
                source.release.set()
                result['phase'] = 'holding reply before header'
                await self.until(source.before_header.is_set, 'maximum reply before its header')
                self.held_connections(disconnected)
                # The inherited host gates allow eight seconds each; admission
                # must finish promptly, not consume the phone's 12 s timeout.
                async with asyncio.timeout(6):
                    result['phase'] = 'sampling heap before allocations'
                    before = await memory.heap_snapshot(panel)
                    result['before_allocations'] = asdict(before)
                    if self.case == 'export-first':
                        start_export()
                        await admitted_export()
                        before = await memory.heap_snapshot(panel)
                        result['export_before_body'] = asdict(before)
                        result['body_with_export'] = asdict(await self.admit_body(panel, before))
                    else:
                        result['body_before_export'] = asdict(await self.admit_body(panel, before))
                        start_export()
                        if self.expect_rejection:
                            result['phase'] = 'waiting for controlled baseline export rejection'
                            await self.until(disconnected.is_set, 'baseline export allocation failure', 5)
                            check_rejection(bytes(guest.buffer[offset:]), True, progress.is_set())
                            result['controlled_export_rejection'] = True
                            self.export_task.cancel()
                            await asyncio.gather(self.export_task, return_exceptions=True)
                            result['after_export_rejection'] = asdict(await memory.heap_snapshot(panel))
                        else:
                            await admitted_export()
                    if not self.expect_rejection:
                        result['phase'] = 'checking progress while both allocations are held'
                        progress.clear()
                        reports = self.collector_frames
                        await self.until(lambda: progress.is_set() and self.collector_frames > reports,
                                         'validated export and collector progress with the body held', 3)
                        self.held_connections(disconnected)
                        result['both_held'] = asdict(await memory.heap_snapshot(panel))
                        result['collector_reports_while_both_held'] = self.collector_frames - reports
                        result['both_held_ns'] = time.monotonic_ns()
                result['body_released_ns'] = time.monotonic_ns()
                source.body_release.set()

            if self.case != 'oversize':
                result['phase'] = 'waiting for complete receiver UART delivery'
                await self.until(lambda: len(guest.gnss.orbit_aids) == 8,
                                 'all eight selected orbital frames on the UART', 75)
                check_uart(source, guest.gnss)
                result['passed_uart_oracle'] = True
            if not self.expect_rejection:
                result['phase'] = 'running existing full-rate export oracle'
                result['export_latest'] = await self.export_task
                result['passed_export_oracle'] = True
                assert not disconnected.is_set()
                after = len(guest.buffer)
                await connection.disconnect()
                await self.until(lambda: EXPORT_METRICS.search(guest.buffer[after:]),
                                 'completed export queue/service metrics', 5)
                peak, gap = map(int, EXPORT_METRICS.search(guest.buffer[after:]).groups())
                assert 0 < peak < 512 and 0 < gap <= 100_000, (peak, gap)
                result['export_high_water'], result['export_max_service_gap_us'] = peak, gap
            assert self.collector_live(1) and not self.links.collector_closures
            result['phase'] = 'waiting for tracker teardown'
            await guest.wait_text(
                f'{FRAMES} frames, interval=500 ms, IMU 1 live, IMU 2 live, GNSS live'.encode(),
                offset, args.timeout)
            await guest.wait_text(b'\nnsh>', offset)
            exit_offset = len(guest.buffer)
            guest.command('echo aiding-export-exit:$?')
            await guest.wait_text(b'\naiding-export-exit:0\n', exit_offset)
            self.poll()
            assert len(source.queries) == (2 if self.case == 'oversize' else 1), source.queries
            check_uart(source, guest.gnss, rejected=self.case == 'oversize')
            result['passed_uart_oracle'] = True
            assert guest.gnss.writes == [1, 7], guest.gnss.writes
            assert not re.search(rb'PANIC|panicked at|Assertion failed', guest.buffer[offset:])
            check_stack_headroom(bytes(guest.buffer[offset:]))
            result['phase'] = 'joining stack monitor and observing TLS closure'
            stop = len(guest.buffer)
            guest.command('stackmonitor_stop')
            await self.until(lambda: guest.buffer[stop:].count(b'Stack Monitor: Stopped:') >= 2,
                             'stack monitor joined')
            await self.until(lambda: not self.secure, 'TLS closures after tracker join', 5)
            result['after_teardown'] = {name: asdict(row) for name, row in (await read_heap(guest)).items()}
            result['configuration_writes'] = list(guest.gnss.writes)
            result['phase'] = 'complete'
            result['passed'] = True
            print(f'PASS: {self.case}, bound={source.artifact_limit}: export/aiding contract and teardown', flush=True)
        except BaseException as error:
            result['failure'] = repr(error)
            raise
        finally:
            self.links.hold_acl_credits = original_hold
            source.unblock()
            if self.export_task is not None and not self.export_task.done():
                self.export_task.cancel()
            if self.export_task is not None:
                await asyncio.gather(self.export_task, return_exceptions=True)
            result['session_observed_seconds'] = (time.monotonic_ns() - started) / 1e9
            result['queries'] = [dict(row) for row in source.queries]
            result['query_count'] = len(source.queries)
            result['completed_host_tls_body_bytes'] = [
                max(0, row.get('completed_plaintext_write_bytes', 0) - 26)
                for row in source.queries]
            result['uart_time_seeds'] = [
                {key: value.hex() if isinstance(value, bytes) else value for key, value in row.items()}
                for row in guest.gnss.time_aids]
            result['uart_orbits'] = [
                {key: value.hex() if isinstance(value, bytes) else value for key, value in row.items()}
                for row in guest.gnss.orbit_aids]
            result['uart_seed_count'] = len(guest.gnss.time_aids)
            result['uart_orbit_count'] = len(guest.gnss.orbit_aids)
            if source.queries and guest.gnss.orbit_aids:
                query = source.queries[0]
                received = guest.gnss.orbit_aids[-1]['received_ns']
                result['source_sample_to_last_orbit_seconds'] = (received - query['sampled_ns']) / 1e9
                result['host_last_write_to_last_orbit_seconds'] = (
                    received - query['last_completed_write_ns']) / 1e9
            result['collector_frames'] = self.collector_frames
            result['collector_connection'] = self.collector_connection
            result['closed_connections'] = self.closed


def arguments(argv=None):
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('image', type=Path)
    parser.add_argument('--artifact-limit', type=int, choices=(CANDIDATE_LIMIT, GENERIC_LIMIT),
                        default=CANDIDATE_LIMIT)
    parser.add_argument('--case', nargs='+', choices=CASES, default=list(CASES))
    parser.add_argument('--expect-export-rejection', action='store_true')
    parser.add_argument('--qemu', default='qemu-system-xtensa')
    parser.add_argument('--network-qemu', default='qemu-system-xtensa')
    parser.add_argument('--qemu-data')
    parser.add_argument('--nm', default='xtensa-esp32s3-elf-nm')
    parser.add_argument('--timeout', type=float, default=140)
    parser.add_argument('--log', type=Path, default=Path('target/gnss-aiding-export-evidence/export.log'))
    args = parser.parse_args(argv)
    if args.expect_export_rejection and (args.artifact_limit != GENERIC_LIMIT or args.case != ['aiding-first']):
        parser.error('expected rejection is only the 65536-byte aiding-first baseline')
    args.wall_clock = True
    return args


def main():
    from coexist import Scenario as Links
    from dashboard import run

    args = arguments()
    log_base = args.log
    log_base.parent.mkdir(parents=True, exist_ok=True)
    report = {'complete': False, 'artifact_limit': args.artifact_limit, 'observations': [],
              'limits': ['instrumented QEMU, not physical timing or receiver-use evidence',
                         'heap maxused is cumulative since boot; phases are sampled states',
                         'synthetic exact-size body, not provider orbital truth',
                         'one lifetime per boot; no repeated recovery claim',
                         'oversize allocation ordering remains source/host evidence']}
    try:
        for case in args.case:
            args.log = log_base.with_name(f'{log_base.stem}-{case}.log')
            source = Source(case, args.artifact_limit)
            result = {'case': case, 'expected_request_bound': args.artifact_limit,
                      'advertised_body_bytes': args.artifact_limit + int(case == 'oversize'),
                      'planned_body_bytes': 0 if case == 'oversize' else len(source.body),
                      'initial_time_frame_count': (args.artifact_limit - 8 * 76) // 32,
                      'body_sha256': hashlib.sha256(source.body).hexdigest()}
            report['observations'].append(result)
            with tempfile.TemporaryDirectory(prefix='nxrs-aiding-export-', dir='/tmp') as folder:
                directory = Path(folder)
                with collector(directory, close_first=False, idle_timeout=30, handler=TimeReceive) as (server, pin):
                    server.time_source = source
                    try:
                        with network(directory, args.network_qemu, server.server_address[1]) as ethernet, args.log.open('wb') as log:
                            links = Links(server, pin, ethernet)
                            scenario = ExportScenario(links, source, case, result, args.expect_export_rejection)
                            try:
                                asyncio.run(run(args, log, scenario.exercise, links.attach))
                            except BaseException as error:
                                try:
                                    write_tcp_trace(log, links.stamp)
                                except Exception as diagnostic_error:
                                    error.add_note(f'TCP trace unavailable: {diagnostic_error}')
                                raise
                    finally:
                        source.unblock()
        report['complete'] = True
    except BaseException as error:
        report['failure'] = repr(error)
        raise
    finally:
        log_base.with_suffix('.json').write_text(json.dumps(report, indent=2) + '\n')


if __name__ == '__main__':
    main()
