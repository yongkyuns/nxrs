#!/usr/bin/env python3
"""Qualify GNSS time/artifact aiding alongside live BLE and collector TLS in QEMU."""
import argparse
import asyncio
from datetime import datetime, timedelta, timezone
import io
import json
from pathlib import Path
import re
import struct
import tempfile
import threading
import time

from sensors import check_imus, check_live, ubx
from upload import COLLECTOR, Receive, collector, network

REQUEST = b'NXT1' + bytes(9)
SOURCE_UTC_MS = 1_800_000_000_123
SOURCE_ERROR_MS = 11  # Includes the fixture's millisecond quantization.
ORBIT_CASES = ('live', 'predicted', 'artifact-malformed', 'artifact-truncated',
               'artifact-oversize', 'artifact-format', 'artifact-loss')
CASES = ('valid', 'unavailable', 'wrong-pin', 'truncated', 'delayed', 'receiver-utc', 'ppp-loss') + ORBIT_CASES
ARTIFACT_FORMAT = b'MGA1'
ARTIFACT_LIMIT = 44 * 1024  # Motion Tracker app bound; generic wire/receiver bound remains 64 KiB.
CACHE_PATH = '/aiding/cache'


def tracker_command(frames, port, collector_pin, time_pin, product=None, cache=None):
    command = (
        f'motion_tracker --frames {frames} --interval-ms 500 --stream-usb --ble '
        f'--cellular-apn nxrs.test --collector {COLLECTOR}:{port} --collector-pin {collector_pin} '
        f'--cellular-report-secs 1 --time-relay {COLLECTOR}:{port} --time-pin {time_pin}')
    if product is not None:
        command += f' --aiding {product}'
    if cache is not None:
        command += f' --aiding-cache {cache}'
    return command


def orbital_fixture(predicted):
    """Synthetic protocol records with exact identity, never orbit truth.

    A deliberately old captured time record must be replaced on each transfer.
    Predicted data covers seven dates so a later cache run must select new bytes.
    """
    initial = ubx(0x13, 0x40, bytes.fromhex('10000080e807021d173b3a00c0d454070200000040489014'))
    records = {}
    date = datetime.fromtimestamp(SOURCE_UTC_MS // 1000, timezone.utc).date()
    for day in range(7 if predicted else 1):
        selected = []
        for sv in ((1, 32) if predicted else (1, 7, 16, 32)):
            payload = bytearray(76 if predicted else 68)
            payload[2] = sv
            if predicted:
                stamp = date + timedelta(days=day)
                payload[4:7] = bytes((stamp.year - 2000, stamp.month, stamp.day))
                payload[8:72] = bytes((sv + day * 17 + index) % 256 for index in range(64))
            else:
                payload[0] = 1
                struct.pack_into('<HH', payload, 8, 256 + sv, 21_600)
                struct.pack_into('<H', payload, 40, 21_600)
                payload[42:68] = bytes((sv + index) % 256 for index in range(26))
            selected.append(ubx(0x13, 0x20 if predicted else 0, payload))
        records[day] = selected
    return initial + b''.join(packet for selected in records.values() for packet in selected), records


class TimeSource:
    """A controlled UTC clock and one reply gate; it asserts no host UTC quality."""

    def __init__(self, case):
        self.case = case
        self.origin_ns = time.monotonic_ns()
        self.utc_offset_ms = 0
        self.release = threading.Event()
        self.queries = []
        self.lock = threading.Lock()

    def reply(self, secure, stream, connection):
        assert stream.read(len(REQUEST)) == REQUEST, 'invalid NXT1 request'
        sampled_ns = time.monotonic_ns()
        query = {
            'connection': connection,
            'protocol': 'NXT1',
            'sampled_ns': sampled_ns,
            'unix_ms': SOURCE_UTC_MS + self.utc_offset_ms + (sampled_ns - self.origin_ns) // 1_000_000,
            'sent_ns': None,
        }
        with self.lock:
            self.queries.append(query)
            number = len(self.queries)
        assert number <= 2, 'more than two admitted startup time queries'
        assert self.release.wait(25), 'test did not release its bounded UTC reply'
        unavailable = self.case == 'unavailable' or (number > 1 and self.case in ('delayed', 'ppp-loss'))
        packet = (b'NXT1\1' + bytes(12) if unavailable else
                  struct.pack('>4sBqI', b'NXT1', 0, query['unix_ms'], SOURCE_ERROR_MS))
        query['sent_ns'] = time.monotonic_ns()
        secure.sendall(packet[:9] if self.case == 'truncated' else packet)


class ArtifactSource(TimeSource):
    """One typed artifact reply, or a fresh NXT1 sample for the cached run."""

    def __init__(self, case, *, artifact_limit=ARTIFACT_LIMIT):
        super().__init__(case)
        assert 0 < artifact_limit <= 64 * 1024, 'invalid expected artifact request bound'
        self.artifact_limit = artifact_limit
        self.predicted = case == 'predicted'
        self.body, self.records = orbital_fixture(self.predicted)
        self.finish = threading.Event()

    def reply(self, secure, stream, connection):
        request = stream.read(13)
        if request == REQUEST:
            assert self.predicted and self.utc_offset_ms != 0, 'unexpected time-only fallback'
            return super().reply(secure, io.BytesIO(request), connection)
        expected = (b'NXA1' + ARTIFACT_FORMAT + bytes((int(self.predicted), 7 if self.predicted else 0))
                    + self.artifact_limit.to_bytes(3, 'big'))
        assert request == expected, 'invalid NXA1 format/product/horizon/bound'
        query = {'connection': connection, 'protocol': 'NXA1', 'sampled_ns': None,
                 'unix_ms': None, 'sent_ns': None, 'partial_ns': None}
        with self.lock:
            self.queries.append(query)
            number = len(self.queries)
        assert number <= 2, 'more than two admitted artifact queries'
        assert self.release.wait(25), 'test did not release its bounded artifact reply'
        sampled_ns = time.monotonic_ns()
        query['sampled_ns'] = sampled_ns
        query['unix_ms'] = SOURCE_UTC_MS + self.utc_offset_ms + (sampled_ns - self.origin_ns) // 1_000_000
        body, status, format_id = self.body, 0, ARTIFACT_FORMAT
        if self.case == 'artifact-malformed':
            body = body[:-1] + bytes((body[-1] ^ 1,))
        if self.case == 'artifact-format':
            format_id = b'BAD1'
        length = self.artifact_limit + 1 if self.case == 'artifact-oversize' else len(body)
        if self.case == 'artifact-loss' and number > 1:
            body, length, status = b'', 0, 1
        packet = struct.pack('>4sB4sBqII', b'NXA1', status, format_id, int(self.predicted),
                             query['unix_ms'] if status == 0 else 0,
                             SOURCE_ERROR_MS if status == 0 else 0, length) + body
        if self.case == 'artifact-truncated':
            packet = packet[:-13]
        elif self.case == 'artifact-oversize':
            packet = packet[:26]
        if self.case == 'artifact-loss' and number == 1:
            secure.sendall(packet[:26 + len(body) // 2])
            query['partial_ns'] = time.monotonic_ns()
            assert self.finish.wait(25), 'test did not retire its interrupted artifact response'
        else:
            # Match the relay's bounded TLS writes and the firmware record
            # buffer. The multi-day prediction response exceeds one chunk.
            for offset in range(0, len(packet), 1024):
                secure.sendall(packet[offset:offset + 1024])
        query['sent_ns'] = time.monotonic_ns()


class TimeReceive(Receive):
    def handle(self):
        try:
            super().handle()
        except Exception as error:
            # Fail the owning scenario immediately, not just the handler thread.
            self.server.events.put((None, 'invalid', repr(error)))

    def receive(self, secure, stream, connection):
        # One existing TCP destination carries both protocols on separate TLS
        # connections. Never add a second guest route or disable peer pinning.
        try:
            if stream.peek(1)[:1] == b'N':
                self.server.time_source.reply(secure, stream, connection)
            else:
                super().receive(secure, stream, connection)
        finally:
            # Pin rejection can complete TLS and then close without any query.
            # A clean EOF is not an SSLError on Python's default TLS sockets.
            self.server.events.put((connection, 'finished', None))


def check_seed(aid, query, *, max_accuracy_ns=15_000_000_000):
    """The UART estimate must enclose the independently timed source interval."""
    elapsed_ns = aid['received_ns'] - query['sampled_ns']
    assert elapsed_ns >= 0
    source_now_ns = query['unix_ms'] * 1_000_000 + elapsed_ns
    error_ns = SOURCE_ERROR_MS * 1_000_000
    assert aid['unix_ns'] - aid['accuracy_ns'] <= source_now_ns - error_ns, (aid, query)
    assert aid['unix_ns'] + aid['accuracy_ns'] >= source_now_ns + error_ns, (aid, query)
    assert SOURCE_ERROR_MS * 1_000_000 < aid['accuracy_ns'] < max_accuracy_ns, aid
    assert query['unix_ms'] * 1_000_000 <= aid['unix_ns'] < (query['unix_ms'] + 2_000) * 1_000_000, aid


def check_unseeded(reading):
    check_imus(reading)
    assert reading['gnss'] == {'state': 'stale'}, reading
    for source in [*reading['imu'], reading['gnss']]:
        assert source.get('utc_ms') is None, 'aiding fabricated a telemetry clock anchor'


def write_tcp_trace(log, stamp):
    trace = {
        'attached': stamp is not None,
        'omitted': stamp.tcp_trace_omitted if stamp is not None else 0,
        'headers': stamp.tcp_trace if stamp is not None else [],
    }
    log.write(b'\n[time-aiding TCP headers; first 64 only] ' + json.dumps(trace).encode() + b'\n')
    log.flush()


class Scenario:
    # Defaults cover the original small corpus. Maximum-payload experiments
    # can select the existing product budgets without changing its deadlines.
    artifact_frames = 60
    artifact_completion_timeout = 10
    artifact_max_accuracy_ns = 15_000_000_000

    def __init__(self, links, source, pin):
        self.links = links
        self.source = source
        self.pin = pin
        self.frames = []
        self.secure = set()
        self.closed = []
        self.ble = []
        self.ble_task = None

    def poll(self):
        if self.ble_task is not None and self.ble_task.done():
            self.ble_task.result()
        server = self.links.server
        while not server.events.empty():
            connection, event, value = server.events.get_nowait()
            if event == 'secure':
                self.secure.add(connection)
            elif event in ('closed', 'finished'):
                self.secure.discard(connection)
                self.closed.append((connection, value))
            elif event == 'frame':
                self.frames.append((connection, value[1]))
            elif event == 'invalid':
                raise AssertionError(f'fixture protocol failure: {value}')
        return True

    async def exercise(self, guest, panel, phone, args):
        if isinstance(self.source, ArtifactSource):
            return await self.exercise_artifact(guest, panel, phone, args)
        # Native dependencies are needed only for a QEMU run, not decoder/TLS
        # fixture tests. Reuse the established BLE peer and PPP attachment.
        from coexist import check_stack_headroom, start_stack_monitor
        from dashboard import SecureStream, connect, wait_until

        async def until(predicate, label, timeout=10):
            await wait_until(lambda: self.poll() and predicate(), label, timeout)

        async def more_ble(count=2):
            before = len(self.ble)
            await until(lambda: len(self.ble) >= before + count, 'continuing BLE telemetry')

        def guest_ms():
            return guest.samples[-1]['imu'][0].get('received_ms', 0) if guest.samples else 0

        source, stamp = self.source, self.links.stamp
        guest.moving_fix = {'replay': True, 'utc': None, 'valid_fix': False}
        await guest.wait_text(b'nsh>')
        if source.case == 'valid':
            await start_stack_monitor(guest)
        offset = len(guest.buffer)
        frames = 180 if source.case == 'ppp-loss' else 60
        time_pin = ('0' if self.pin[0] != '0' else '1') + self.pin[1:] if source.case == 'wrong-pin' else self.pin
        guest.command(tracker_command(frames, stamp.port, self.pin, time_pin))
        key = await panel.pairing_key()
        connection, rx, tx = await connect(phone)
        disconnected = asyncio.Event()
        connection.once(connection.EVENT_DISCONNECTION, lambda _: disconnected.set())
        stream = SecureStream(rx, tx, key)
        await asyncio.wait_for(stream.handshake(), 5)

        async def read_ble():
            while True:
                reading = await asyncio.wait_for(stream.sample(), 5)
                check_imus(reading)
                self.ble.append(reading)

        self.ble_task = asyncio.create_task(read_ble())
        try:
            await until(lambda: len(self.frames) >= 2 and len(self.ble) >= 2,
                        'simultaneous BLE and collector telemetry')
            check_unseeded(self.ble[-1])
            assert not guest.gnss.time_aids
            if source.case == 'wrong-pin':
                await until(lambda: any(number != self.frames[-1][0] for number, _ in self.closed),
                            'rejected relay TLS pin')
                assert not source.queries, 'wrong pin admitted a time request'
                await more_ble()
            else:
                await until(lambda: bool(source.queries), 'authenticated NXT1 query')
                query = source.queries[0]
                collector_connection = self.frames[-1][0]
                assert query['connection'] in self.secure and collector_connection in self.secure
                assert query['connection'] != collector_connection and query['sent_ns'] is None
                print('PASS: BLE, collector and time-relay TLS contexts coexist before the reply', flush=True)
                if source.case == 'receiver-utc':
                    guest.moving_fix = {}
                    await until(lambda: any('utc_ms' in item['gnss'] for item in guest.samples),
                                'receiver UTC while the relay reply is held')
                    await more_ble()
                elif source.case == 'delayed':
                    start = guest_ms()
                    await until(lambda: guest_ms() - start >= 13_500,
                                'relay query expiry with ordinary NAV traffic', 18)
                elif source.case == 'ppp-loss':
                    outage_offset = len(guest.buffer)
                    stamp.terminate_link()
                    await guest.wait_text(b'cellular Retrying(LinkLost)', outage_offset)
                    await more_ble(3)
                    await until(lambda: stamp.denied, 'PPP redial refused while BLE continues')
                source.release.set()
                await until(lambda: query['sent_ns'] is not None, 'released time reply')
                if source.case == 'valid':
                    await until(lambda: len(guest.gnss.time_aids) == 1, 'MGA-INI-TIME_UTC on the receiver UART')
                    check_seed(guest.gnss.time_aids[0], query)
                    await more_ble(3)
                    check_unseeded(self.ble[-1])
                elif source.case == 'ppp-loss':
                    stamp.hold = False
                    await until(lambda: len(source.queries) == 2, 'one remaining startup time attempt after PPP recovery', 45)
                    await until(lambda: source.queries[1]['sent_ns'] is not None, 'unavailable second time response')
                    after_second = guest_ms()
                    await until(lambda: guest_ms() - after_second >= 35_000,
                                'exhausted startup budget across the next retry interval', 40)
                    assert len(source.queries) == 2 and not guest.gnss.time_aids
                    assert len({number for number, _ in self.frames}) >= 2, 'collector did not recover on PPP'
                    check_unseeded(self.ble[-1])
                else:
                    await more_ble()
                    assert not guest.gnss.time_aids, f'{source.case} supplied an invalid seed'
            if source.case != 'receiver-utc':
                check_unseeded(self.ble[-1])
            expected_aids = 1 if source.case == 'valid' else 0
            assert len(guest.gnss.time_aids) == expected_aids
            before = len(self.ble)
            guest.moving_fix = {}
            await until(lambda: len(self.ble) > before and self.ble[-1]['gnss']['state'] == 'live'
                        and self.frames[-1][1]['gnss']['state'] == 'live',
                        'normal navigation restored on both transports')
            check_live(self.ble[-1])
            await more_ble()
            check_live(self.ble[-1])
            assert not disconnected.is_set()
            assert self.ble[-1]['imu'][0]['seq'] > self.ble[0]['imu'][0]['seq']
            assert len(guest.gnss.time_aids) == expected_aids
            await connection.disconnect()
            self.ble_task.cancel()
            await asyncio.gather(self.ble_task, return_exceptions=True)
            self.ble_task = None
            await guest.wait_text(f'{frames} frames, interval=500 ms, IMU 1 live, IMU 2 live, GNSS live'.encode(),
                                  offset, args.timeout)
            await guest.wait_text(b'\nnsh>', offset)
            exit_offset = len(guest.buffer)
            guest.command('echo time-aiding-exit:$?')
            await guest.wait_text(b'time-aiding-exit:0', exit_offset)
            self.poll()
            expected_queries = 0 if source.case == 'wrong-pin' else 2 if source.case == 'ppp-loss' else 1
            assert len(source.queries) == expected_queries, source.queries
            assert len(guest.gnss.time_aids) == expected_aids, guest.gnss.time_aids
            assert guest.gnss.writes == [1, 7], guest.gnss.writes
            assert not re.search(rb'PANIC|panicked at|Assertion failed', guest.buffer)
            if source.case == 'valid':
                check_stack_headroom(bytes(guest.buffer[offset:]))
            print(f'PASS: {source.case}: {len(source.queries)} time queries, {expected_aids} UART seeds; '
                  'BLE, collector and navigation remained available; receiver configuration restored', flush=True)
        finally:
            source.release.set()
            if self.ble_task is not None:
                self.ble_task.cancel()
                await asyncio.gather(self.ble_task, return_exceptions=True)

    async def exercise_artifact(self, guest, panel, phone, args):
        from coexist import check_stack_headroom, start_stack_monitor
        from dashboard import SecureStream, connect, wait_until

        async def until(predicate, label, timeout=10):
            await wait_until(lambda: self.poll() and predicate(), label, timeout)

        async def more_ble(count=2):
            before = len(self.ble)
            await until(lambda: len(self.ble) >= before + count, 'continuing BLE telemetry')

        async def shell(command):
            offset = len(guest.buffer)
            guest.command(command)
            await guest.wait_text(b'\nnsh>', offset)
            offset = len(guest.buffer)
            guest.command('echo artifact-setup:$?')
            await guest.wait_text(b'\nartifact-setup:0\n', offset)

        source, stamp = self.source, self.links.stamp
        success = source.case in ('live', 'predicted')
        await guest.wait_text(b'nsh>')
        if success:
            # The existing monitor survives both predicted tracker sessions;
            # check each run's snapshots against the unchanged headroom floor.
            await start_stack_monitor(guest)
        if source.predicted:
            # Explicit disposable storage, supplied by this qualification profile.
            # Survives a tracker restart; this is not reboot/power-loss evidence.
            await shell('mkdir /aiding')
            await shell('mount -t tmpfs /aiding')
        previous_key = None
        for run in range(2 if source.predicted else 1):
            self.frames.clear()
            self.ble.clear()
            before_aids = len(guest.gnss.time_aids)
            before_orbits = len(guest.gnss.orbit_aids)
            before_frames = len(guest.gnss.aiding_frames)
            if run:
                source.utc_offset_ms = 86_400_000
                source.release.set()  # Fresh NXT1 has no artificial cache age.
            guest.moving_fix = {'replay': True, 'utc': None, 'valid_fix': False}
            offset, samples = len(guest.buffer), len(guest.samples)
            frames = 120 if source.case == 'artifact-loss' else self.artifact_frames
            guest.command(tracker_command(frames, stamp.port, self.pin, self.pin,
                                          'predicted' if source.predicted else 'live',
                                          CACHE_PATH if source.predicted else None))
            await until(lambda: len(guest.samples) > samples, 'tracker sensor report')
            key = await panel.pairing_key(previous=previous_key)
            previous_key = key
            connection, rx, tx = await connect(phone)
            disconnected = asyncio.Event()
            connection.once(connection.EVENT_DISCONNECTION, lambda _: disconnected.set())
            stream = SecureStream(rx, tx, key)
            await asyncio.wait_for(stream.handshake(), 5)

            async def read_ble():
                while True:
                    reading = await asyncio.wait_for(stream.sample(), 5)
                    check_imus(reading)
                    self.ble.append(reading)

            self.ble_task = asyncio.create_task(read_ble())
            try:
                await until(lambda: len(self.frames) >= 2 and len(self.ble) >= 2,
                            'simultaneous BLE and collector telemetry')
                check_unseeded(self.ble[-1])
                await until(lambda: len(source.queries) > run, 'authenticated assistance query')
                query = source.queries[run]
                assert query['protocol'] == ('NXT1' if run else 'NXA1'), source.queries
                if not run:
                    assert len(guest.gnss.aiding_frames) == before_frames
                    assert query['connection'] in self.secure and self.frames[-1][0] in self.secure
                    assert query['connection'] != self.frames[-1][0] and query['sent_ns'] is None
                source.release.set()
                if source.case == 'artifact-loss':
                    await until(lambda: query['partial_ns'] is not None, 'partial artifact body')
                    outage_offset = len(guest.buffer)
                    stamp.terminate_link()
                    await guest.wait_text(b'cellular Retrying(LinkLost)', outage_offset)
                    source.finish.set()
                    await more_ble(3)
                    assert len(guest.gnss.aiding_frames) == before_frames
                    stamp.hold = False
                    await until(lambda: len(source.queries) == 2,
                                'bounded assistance retry after PPP recovery', 45)
                    await until(lambda: source.queries[1]['sent_ns'] is not None,
                                'unavailable retry response')
                    assert len({number for number, _ in self.frames}) >= 2, 'collector did not recover'
                else:
                    await until(lambda: query['sent_ns'] is not None, 'complete or rejected source reply')
                if success:
                    expected = source.records[run]
                    await until(lambda: len(guest.gnss.orbit_aids) == before_orbits + len(expected),
                                'complete selected orbital frames on the UART',
                                self.artifact_completion_timeout)
                    assert len(guest.gnss.time_aids) == before_aids + 1
                    seed = guest.gnss.time_aids[-1]
                    check_seed(seed, query, max_accuracy_ns=self.artifact_max_accuracy_ns)
                    received = [record['frame'] for record in guest.gnss.orbit_aids[before_orbits:]]
                    assert received == expected, 'selected records changed, reordered, or lost'
                    assert guest.gnss.aiding_frames[before_frames:] == [seed['frame'], *expected]
                    assert seed['frame'] != source.body[:32], 'stale captured initial time was replayed'
                    if run:
                        assert len(source.queries) == 2, 'cached delivery fetched another dataset'
                        assert seed['unix_ns'] - guest.gnss.time_aids[-2]['unix_ns'] >= 86_400_000_000_000
                await more_ble(3)
                check_unseeded(self.ble[-1])
                if not success:
                    assert len(guest.gnss.aiding_frames) == before_frames, 'incomplete/invalid artifact reached UART'
                before = len(self.ble)
                guest.moving_fix = {}
                await until(lambda: len(self.ble) > before and self.ble[-1]['gnss']['state'] == 'live'
                            and self.frames[-1][1]['gnss']['state'] == 'live',
                            'navigation restored on BLE and collector')
                check_live(self.ble[-1])
                await more_ble()
                assert not disconnected.is_set()
                assert self.ble[-1]['imu'][0]['seq'] > self.ble[0]['imu'][0]['seq']
                await connection.disconnect()
                self.ble_task.cancel()
                await asyncio.gather(self.ble_task, return_exceptions=True)
                self.ble_task = None
                await guest.wait_text(
                    f'{frames} frames, interval=500 ms, IMU 1 live, IMU 2 live, GNSS live'.encode(),
                    offset, args.timeout)
                await guest.wait_text(b'\nnsh>', offset)
                exit_offset = len(guest.buffer)
                guest.command('echo artifact-exit:$?')
                await guest.wait_text(b'\nartifact-exit:0\n', exit_offset)
                self.poll()
                expected_queries = 2 if source.case == 'artifact-loss' else run + 1
                assert len(source.queries) == expected_queries, source.queries
                assert guest.gnss.writes == [1, 7] * (run + 1), guest.gnss.writes
                assert not re.search(rb'PANIC|panicked at|Assertion failed', guest.buffer)
                if success:
                    check_stack_headroom(bytes(guest.buffer[offset:]))
                if not success:
                    assert len(guest.gnss.aiding_frames) == before_frames
                print(f'PASS: {source.case}, run {run + 1}: {query["protocol"]}; '
                      f'{len(guest.gnss.orbit_aids) - before_orbits} exact orbital frames; '
                      'BLE, collector and NAV continued; configuration restored', flush=True)
            finally:
                source.release.set()
                source.finish.set()
                if self.ble_task is not None:
                    self.ble_task.cancel()
                    await asyncio.gather(self.ble_task, return_exceptions=True)
                    self.ble_task = None


def main():
    from coexist import Scenario as Links
    from dashboard import run

    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('image', type=Path)
    parser.add_argument('--qemu', default='qemu-system-xtensa')
    parser.add_argument('--network-qemu', default='qemu-system-xtensa')
    parser.add_argument('--qemu-data')
    parser.add_argument('--nm', default='xtensa-esp32s3-elf-nm')
    parser.add_argument('--case', nargs='+', choices=CASES, default=['valid'])
    parser.add_argument('--artifact-limit', type=int, default=ARTIFACT_LIMIT,
                        help='exact expected Motion Tracker NXA1 request bound')
    parser.add_argument('--timeout', default=120, type=float)
    parser.add_argument('--log', type=Path, default=Path('target/tracker-coexist-sim/time-aiding.log'))
    args = parser.parse_args()
    args.wall_clock = True
    args.log.parent.mkdir(parents=True, exist_ok=True)
    log_base = args.log
    for case in args.case:
        args.log = log_base.with_name(f'{log_base.stem}-{case}{log_base.suffix}')
        source = (ArtifactSource(case, artifact_limit=args.artifact_limit)
                  if case in ORBIT_CASES else TimeSource(case))
        with tempfile.TemporaryDirectory(prefix='nxrs-time-aiding-', dir='/tmp') as folder:
            directory = Path(folder)
            with collector(directory, close_first=False, idle_timeout=30, handler=TimeReceive) as (server, pin):
                server.time_source = source
                try:
                    with network(directory, args.network_qemu, server.server_address[1]) as ethernet, args.log.open('wb') as log:
                        links = Links(server, pin, ethernet)
                        scenario = Scenario(links, source, pin)
                        try:
                            asyncio.run(run(args, log, scenario.exercise, links.attach))
                        except BaseException as error:
                            try:
                                write_tcp_trace(log, links.stamp)
                            except Exception as diagnostic_error:
                                error.add_note(f'TCP trace unavailable: {diagnostic_error}')
                            raise
                finally:
                    source.release.set()
                    if isinstance(source, ArtifactSource):
                        source.finish.set()


if __name__ == '__main__':
    main()
