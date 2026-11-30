#!/usr/bin/env python3
"""Maximum GNSS artifact memory beside the existing three-TLS QEMU oracle.

The heap probe runs in the fixture's touch task. Its allocator lock/deferred-free
work perturbs timing; sampled usage and native lifetime maxused are not a bound
on peak memory, and no physical timing or receiver-use claim is made.
"""
import argparse
import asyncio
from dataclasses import asdict
import hashlib
import json
import math
from pathlib import Path
import struct
import sys
import tempfile
import threading
import time

ROOT = Path(__file__).resolve().parents[3]
sys.path.insert(0, str(ROOT / 'tests/nuttx-std/tracker-sim'))
sys.path.insert(0, str(ROOT / 'tests/host'))

from sensors import ubx
from test_nuttx_memory import HeapRow, validate_heap_cycles
from time_aiding import (ARTIFACT_LIMIT, SOURCE_ERROR_MS, ArtifactSource, Scenario, TimeReceive,
                        orbital_fixture, write_tcp_trace)
from upload import collector, network


# These are observation budgets for the unchanged product limits in
# communications/aiding.rs and hal/gnss/src/aiding.rs, not new product deadlines.
ARTIFACT_EXCHANGE_SECONDS = 45
ARTIFACT_INJECTION_SECONDS = 30
LIVE_SESSION_SECONDS = 10 + ARTIFACT_EXCHANGE_SECONDS + ARTIFACT_INJECTION_SECONDS + 10
# Reports are 500 ms apart; include both endpoints of the session interval.
LIVE_FRAMES = 2 * LIVE_SESSION_SECONDS + 1
CYCLES = {'live': 3, 'artifact-loss': 2, 'artifact-oversize': 1}
# Ten seconds each for initial shell/baseline, then the longest boot's sessions:
# monitor start/prompt (20), tracker exit/prompt (20), monitor join (10),
# observed TLS closure (5), and post-session heap read (10).
BOOT_TIMEOUT_SECONDS = 20 + CYCLES['live'] * (LIVE_SESSION_SECONDS + 20 + 20 + 10 + 5 + 10)
# Retain the existing <2 s nominal seed-center offset. Bound source error,
# 1,000 ppm drift, and the three outward millisecond rounding steps, then round
# the ceiling outward to a whole second. This is a precision ceiling, not the
# independent source-interval containment oracle in check_seed.
SEED_TIME_WINDOW_MS = (ARTIFACT_EXCHANGE_SECONDS + 2) * 1_000
SEED_DRIFT_MS = math.ceil(SEED_TIME_WINDOW_MS * 1_000 / 1_000_000)
ARTIFACT_MAX_ACCURACY_NS = math.ceil(
    (SEED_TIME_WINDOW_MS + SOURCE_ERROR_MS + SEED_DRIFT_MS + 3) / 1_000) * 1_000_000_000


def maximum_live():
    """Exact admission/scan stress, not a plausible provider dataset/orbit truth."""
    original, _ = orbital_fixture(False)
    initial = original[:32]
    records = []
    for sv in range(1, 9):
        payload = bytearray(68)
        payload[0], payload[2] = 1, sv
        struct.pack_into('<HH', payload, 8, 256 + sv, 21_600)
        struct.pack_into('<H', payload, 40, 21_600)
        payload[42:68] = bytes((sv + index) % 256 for index in range(26))
        records.append(ubx(0x13, 0, payload))
    body = initial * 2029 + b''.join(records)
    assert len(body) == 2029 * 32 + 8 * 76 == ARTIFACT_LIMIT
    return body, {0: records}


def decode_heap(data):
    heap = HeapRow(*struct.unpack('<7I', data))
    assert 0 < heap.total < 16 * 1024 * 1024, heap
    assert heap.used + heap.free == heap.total, heap
    assert heap.used <= heap.maxused <= heap.total, heap
    assert 0 < heap.maxfree <= heap.free and heap.nused > 0 and heap.nfree > 0, heap
    return heap


async def heap_snapshot(panel):
    """One outstanding request; read only the acknowledged scalar generation."""
    previous = await panel.word('tracker_heap_ack')
    assert await panel.word('tracker_heap_request') == previous, 'heap request already pending'
    sequence = previous + 1
    assert sequence < 2 ** 32, 'heap snapshot sequence exhausted'
    await panel.query(f'writel {panel.addresses["tracker_heap_request"]:#x} {sequence}')
    async with asyncio.timeout(3):
        while await panel.word('tracker_heap_ack') != sequence:
            await asyncio.sleep(0.01)
    data = await panel.read('tracker_heap_values', 28)
    assert await panel.word('tracker_heap_ack') == sequence, 'heap snapshot changed while read'
    assert await panel.word('tracker_heap_request') == sequence
    return decode_heap(data)


def allocated_delta(before, held):
    assert held.total == before.total, 'heap inventory changed'
    delta = held.used - before.used
    assert delta >= ARTIFACT_LIMIT, (
        f'maximum body allocation not established: native used delta {delta} B; '
        f'before={before}, held={held}')
    return delta


class HeldSource(ArtifactSource):
    def __init__(self, case):
        super().__init__(case)
        self.body, self.records = maximum_live()
        self.before_header = threading.Event()
        self.header_release = threading.Event()
        self.first_chunk_sent = threading.Event()
        self.body_release = threading.Event()

    def unblock(self):
        for event in (self.release, self.header_release, self.body_release, self.finish):
            event.set()

    def reply(self, secure, stream, connection):
        source = self

        class HeldWrite:
            first = True

            def sendall(self, packet):
                # Only the first valid maximum response is held. The loss
                # case's one unavailable retry preserves the original oracle.
                hold = (self.first and len(source.queries) == 1
                        and source.case != 'artifact-oversize')
                self.first = False
                if hold:
                    source.before_header.set()
                    assert source.header_release.wait(8), 'pre-header probe did not finish'
                # The original small loss fixture sends its partial body in
                # one call. At 64 KiB that would exceed the firmware TLS record
                # bound. Retain the relay's <=1024-byte write contract here.
                query = source.queries[-1]
                assert query['connection'] == connection
                for offset in range(0, len(packet), 1024):
                    chunk = packet[offset:offset + 1024]
                    secure.sendall(chunk)
                    now = time.monotonic_ns()
                    query.setdefault('first_completed_write_ns', now)
                    query['last_completed_write_ns'] = now
                    query['completed_plaintext_write_bytes'] = (
                        query.get('completed_plaintext_write_bytes', 0) + len(chunk))
                    if hold and offset == 0:
                        source.first_chunk_sent.set()
                        assert source.body_release.wait(8), 'allocated-body probe did not finish'

        super().reply(HeldWrite(), stream, connection)


class MemoryScenario(Scenario):
    # The original 10 s post-sendall wait did not include the still-buffered
    # 64 KiB TCP response. Observe the existing 45 s download + 30 s injection
    # budgets. Keep source-interval containment and center <2 s unchanged.
    artifact_completion_timeout = ARTIFACT_EXCHANGE_SECONDS + ARTIFACT_INJECTION_SECONDS
    artifact_max_accuracy_ns = ARTIFACT_MAX_ACCURACY_NS

    def __init__(self, links, source, pin, observations):
        super().__init__(links, source, pin)
        self.observations = observations
        self.artifact_frames = LIVE_FRAMES if source.case == 'live' else Scenario.artifact_frames

    async def observe_hold(self, guest, panel, result, console_offset):
        from coexist import check_stack_headroom
        from dashboard import wait_until

        source = self.source
        try:
            await wait_until(lambda: self.poll() and source.before_header.is_set(),
                             'maximum response before header', 20)
            query = source.queries[0]

            def three_tls():
                self.poll()
                assert query['connection'] in self.secure, 'aiding TLS already retired'
                assert self.frames and self.frames[-1][0] in self.secure, 'collector TLS retired'
                assert query['connection'] != self.frames[-1][0]
                assert self.ble_task is not None and not self.ble_task.done()
                assert query['sent_ns'] is None, 'source finished before held-body sample'

            three_tls()
            before = await heap_snapshot(panel)
            result['before_header'] = asdict(before)
            source.header_release.set()
            await wait_until(lambda: self.poll() and source.first_chunk_sent.is_set(),
                             'maximum response first chunk', 4)
            # The sender cannot see when the target consumes its header. Require
            # actual native allocation growth before claiming the body is live.
            async with asyncio.timeout(4):
                while True:
                    held = await heap_snapshot(panel)
                    result['last_allocation_probe'] = asdict(held)
                    if held.used - before.used >= ARTIFACT_LIMIT:
                        break
                    await asyncio.sleep(0.02)
            ble, reports = len(self.ble), len(self.frames)
            await wait_until(lambda: self.poll() and len(self.ble) > ble and len(self.frames) > reports,
                             'BLE and collector progress with maximum body held', 3)
            held = await heap_snapshot(panel)
            three_tls()
            result['held_body'] = asdict(held)
            result['native_used_delta'] = allocated_delta(before, held)
            result['ble_reports_while_held'] = len(self.ble) - ble
            result['collector_reports_while_held'] = len(self.frames) - reports
            # The established stack parser keeps its 15% floor / 20% warning.
            check_stack_headroom(bytes(guest.buffer[console_offset:]))
        except BaseException as error:
            result['probe_failure'] = repr(error)
            raise
        finally:
            source.header_release.set()
            source.body_release.set()

    async def exercise(self, guest, panel, phone, args):
        from coexist import check_stack_headroom, read_heap, start_stack_monitor
        from dashboard import wait_until

        case = self.source.case
        await guest.wait_text(b'nsh>')
        baseline = await read_heap(guest)
        post = []
        original_pairing = panel.pairing_key
        previous_key = None

        async def pairing_key(*, previous=None):
            nonlocal previous_key
            key = await original_pairing(previous=previous_key if previous is None else previous)
            previous_key = key
            return key

        panel.pairing_key = pairing_key
        try:
            # Three success lifetimes, or two interrupted lifetimes, in one
            # boot. Do not reset native allocator or TCP state between them.
            for cycle in range(CYCLES[case]):
                if cycle and case == 'artifact-loss':
                    # Re-arm the host modem's one-shot fault injection after
                    # the previous lifecycle joined. Guest TCP/heap, dial
                    # counters and peer transport state remain intact.
                    stamp = self.links.stamp
                    assert stamp.terminated and stamp.terminate_ack
                    stamp.terminated = stamp.terminate_ack = False
                    stamp.hold = True
                self.source = HeldSource(case)
                self.links.server.time_source = self.source
                # Only reset host observations, after the preceding oracle
                # has verified complete [1, 7] receiver restoration.
                guest.gnss.writes.clear()
                result = {'case': case, 'cycle': cycle + 1,
                          'completion_timeout_seconds': self.artifact_completion_timeout,
                          'seed_accuracy_ceiling_ns': self.artifact_max_accuracy_ns,
                          'fixture_body_bytes': len(self.source.body),
                          'advertised_body_bytes': ARTIFACT_LIMIT + int(case == 'artifact-oversize'),
                          'planned_body_bytes': (0 if case == 'artifact-oversize' else
                                                 ARTIFACT_LIMIT // 2 if case == 'artifact-loss' else ARTIFACT_LIMIT),
                          'body_sha256': hashlib.sha256(self.source.body).hexdigest()}
                self.observations.append(result)
                console_offset = len(guest.buffer)
                before_seeds, before_orbits = len(guest.gnss.time_aids), len(guest.gnss.orbit_aids)
                started_ns = time.monotonic_ns()
                if case != 'live':
                    await start_stack_monitor(guest)
                observer = (asyncio.create_task(self.observe_hold(guest, panel, result, console_offset))
                            if case != 'artifact-oversize' else None)
                try:
                    # Keep the existing independent UTC interval, UART identity,
                    # no-invalid-injection, retry and receiver-restore assertions.
                    await super().exercise_artifact(guest, panel, phone, args)
                    if observer is not None:
                        await observer
                    check_stack_headroom(bytes(guest.buffer[console_offset:]))
                    result['passed_existing_oracle'] = True
                    result['query_count'] = len(self.source.queries)
                    result['configuration_writes'] = list(guest.gnss.writes)
                finally:
                    self.source.unblock()
                    if observer is not None and not observer.done():
                        observer.cancel()
                    if observer is not None:
                        await asyncio.gather(observer, return_exceptions=True)
                    # Record successes and failures. Completed host TLS writes
                    # only prove bytes were queued, not consumed by the target.
                    result['session_observed_seconds'] = (time.monotonic_ns() - started_ns) / 1e9
                    result['queries'] = [dict(query) for query in self.source.queries]
                    result['completed_host_tls_body_bytes'] = (
                        max(0, result['queries'][0].get('completed_plaintext_write_bytes', 0) - 26)
                        if result['queries'] else 0)
                    seeds = guest.gnss.time_aids[before_seeds:]
                    orbits = guest.gnss.orbit_aids[before_orbits:]
                    result['uart_seed_count'], result['uart_orbit_count'] = len(seeds), len(orbits)
                    result['uart_time_seeds'] = [
                        {key: value.hex() if isinstance(value, bytes) else value for key, value in row.items()}
                        for row in seeds]
                    result['uart_orbits'] = [
                        {key: value.hex() if isinstance(value, bytes) else value for key, value in row.items()}
                        for row in orbits]
                    if result['queries'] and orbits:
                        query = result['queries'][0]
                        result['source_sample_to_last_orbit_seconds'] = (
                            orbits[-1]['received_ns'] - query['sampled_ns']) / 1e9
                        result['host_last_write_to_last_orbit_seconds'] = (
                            orbits[-1]['received_ns'] - query['last_completed_write_ns']) / 1e9
                offset = len(guest.buffer)
                guest.command('stackmonitor_stop')
                await wait_until(lambda: guest.buffer[offset:].count(b'Stack Monitor: Stopped:') >= 2,
                                 'stack monitor joined')
                await wait_until(lambda: self.poll() and not self.secure,
                                 'host observed TLS closures after tracker join', 5)
                sample = await read_heap(guest)
                post.append(sample)
                result['after_teardown'] = {name: asdict(heap) for name, heap in sample.items()}
                print(f'PASS: {case} cycle {cycle + 1}: {json.dumps(result, sort_keys=True)}', flush=True)
            if len(post) > 1:
                result['recovery'] = validate_heap_cycles(f'maximum aiding {case}', baseline, post[0], post[1:])
            else:
                result['before_start'] = {name: asdict(heap) for name, heap in baseline.items()}
        finally:
            panel.pairing_key = original_pairing
            self.source.unblock()


def main():
    from coexist import Scenario as Links
    from dashboard import run

    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('image', type=Path)
    parser.add_argument('--qemu', default='qemu-system-xtensa')
    parser.add_argument('--network-qemu', default='qemu-system-xtensa')
    parser.add_argument('--qemu-data')
    parser.add_argument('--nm', default='xtensa-esp32s3-elf-nm')
    parser.add_argument('--timeout', default=BOOT_TIMEOUT_SECONDS, type=float,
                        help='host seconds per boot; default includes all live cycles and lifecycle waits')
    parser.add_argument('--log', type=Path, default=Path('target/gnss-aiding-integrated-memory-evidence/memory.log'))
    args = parser.parse_args()
    args.wall_clock = True
    args.log.parent.mkdir(parents=True, exist_ok=True)
    log_base = args.log
    report = {'complete': False, 'observations': [], 'boot_timeout_seconds': args.timeout,
              'limits': ['instrumented touch-task mallinfo snapshots',
                         'maxused is cumulative native lifetime high-water',
                         'held samples are not a whole-lifecycle peak bound',
                         'synthetic 64 KiB admission/scan stress, not provider orbital truth',
                         'oversize no-allocation ordering is source/host evidence, not a transient native trace',
                         'QEMU does not qualify physical timing or receiver use']}
    try:
        for case in ('live', 'artifact-loss', 'artifact-oversize'):
            args.log = log_base.with_name(f'{log_base.stem}-{case}.log')
            source = HeldSource(case)
            with tempfile.TemporaryDirectory(prefix='nxrs-aiding-memory-', dir='/tmp') as folder:
                directory = Path(folder)
                with collector(directory, close_first=False, idle_timeout=30, handler=TimeReceive) as (server, pin):
                    server.time_source = source
                    try:
                        with network(directory, args.network_qemu, server.server_address[1]) as ethernet, args.log.open('wb') as log:
                            links = Links(server, pin, ethernet)
                            scenario = MemoryScenario(links, source, pin, report['observations'])
                            try:
                                asyncio.run(run(args, log, scenario.exercise, links.attach))
                            except BaseException as error:
                                try:
                                    write_tcp_trace(log, links.stamp)
                                except Exception as diagnostic_error:
                                    error.add_note(f'TCP trace unavailable: {diagnostic_error}')
                                raise
                    finally:
                        server.time_source.unblock()
        report['complete'] = True
    except BaseException as error:
        report['failure'] = repr(error)
        raise
    finally:
        log_base.with_suffix('.json').write_text(json.dumps(report, indent=2) + '\n')


if __name__ == '__main__':
    main()
