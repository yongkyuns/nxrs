import ast
import asyncio
import contextlib
import io
import queue
import threading
import time
from types import SimpleNamespace
import unittest

import qualify


class Wire:
    def __init__(self):
        self.sent = []

    def sendall(self, packet):
        self.sent.append(packet)


def request(limit):
    return b'NXA1MGA1\0\0' + limit.to_bytes(3, 'big')


class ArtifactTests(unittest.TestCase):
    def test_exact_boundary_has_independently_checked_checksum_and_ledger(self):
        for limit, expected_initials in ((45_056, 1389), (65_536, 2029)):
            with self.subTest(limit=limit):
                body, expected = qualify.maximum_live(limit)
                self.assertEqual(len(body), limit)
                position, initials, ephemerides = 0, 0, []
                while position < len(body):
                    self.assertEqual(body[position:position + 3], b'\xb5\x62\x13')
                    length = int.from_bytes(body[position + 4:position + 6], 'little')
                    frame = body[position:position + 8 + length]
                    self.assertEqual(len(frame), length + 8)
                    a = b = 0
                    for byte in frame[2:-2]:
                        a = (a + byte) & 255
                        b = (b + a) & 255
                    self.assertEqual(frame[-2:], bytes((a, b)))
                    payload = frame[6:-2]
                    if frame[3] == 0x40:
                        self.assertEqual(len(frame), 32)
                        self.assertEqual(payload[:2], b'\x10\0')
                        initials += 1
                    else:
                        self.assertEqual(frame[3], 0)
                        self.assertEqual(len(frame), 76)
                        self.assertEqual(payload[:2], b'\1\0')
                        ephemerides.append((payload[2], frame))
                    position += len(frame)
                self.assertEqual(initials, expected_initials)
                self.assertEqual([sv for sv, _ in ephemerides], list(range(1, 9)))
                self.assertEqual([frame for _, frame in ephemerides], expected[0])
        for invalid in (0, 608, 45_057, 65_568):
            with self.subTest(invalid=invalid), self.assertRaises(AssertionError):
                qualify.maximum_live(invalid)

    def test_exact_request_bound_is_required_before_any_query_or_response(self):
        for expected, wrong in ((45_056, 65_536), (65_536, 45_056), (45_056, 45_055)):
            source, wire = qualify.Source('aiding-first', expected), Wire()
            source.unblock()
            with self.assertRaisesRegex(AssertionError, 'invalid NXA1'):
                source.reply(wire, io.BytesIO(request(wrong)), 2)
            self.assertEqual(source.queries, [])
            self.assertEqual(wire.sent, [])

    def test_both_bounds_preserve_header_and_body_gates_and_bounded_tls_writes(self):
        for limit in (45_056, 65_536):
            with self.subTest(limit=limit):
                source, wire, errors = qualify.Source('aiding-first', limit), Wire(), []
                source.release.set()

                def reply():
                    try:
                        source.reply(wire, io.BytesIO(request(limit)), 2)
                    except BaseException as error:
                        errors.append(error)

                task = threading.Thread(target=reply, daemon=True)
                task.start()
                try:
                    self.assertTrue(source.before_header.wait(1))
                    self.assertEqual(wire.sent, [])
                    source.header_release.set()
                    self.assertTrue(source.first_chunk_sent.wait(1))
                    self.assertEqual([len(packet) for packet in wire.sent], [1024])
                    self.assertIsNone(source.queries[0]['sent_ns'])
                    source.body_release.set()
                    task.join(2)
                    self.assertFalse(task.is_alive())
                    self.assertEqual(errors, [])
                    self.assertTrue(all(0 < len(packet) <= 1024 for packet in wire.sent))
                    packet = b''.join(wire.sent)
                    self.assertEqual(int.from_bytes(packet[22:26], 'big'), limit)
                    self.assertEqual(packet[26:], source.body)
                    self.assertEqual(source.queries[0]['completed_plaintext_write_bytes'], 26 + limit)
                finally:
                    source.unblock()
                    task.join(2)

    def test_oversize_advertises_bound_plus_one_and_sends_only_headers(self):
        for limit in (45_056, 65_536):
            source, wire = qualify.Source('oversize', limit), Wire()
            source.release.set()
            for connection in (2, 3):
                source.reply(wire, io.BytesIO(request(limit)), connection)
            self.assertEqual(len(source.queries), 2)
            self.assertEqual([len(packet) for packet in wire.sent], [26, 26])
            for packet in wire.sent:
                self.assertEqual(int.from_bytes(packet[22:26], 'big'), limit + 1)
            self.assertFalse(source.before_header.is_set())
            self.assertFalse(source.first_chunk_sent.is_set())


class OracleTests(unittest.TestCase):
    def test_baseline_requires_typed_failure_disconnect_and_no_admission(self):
        expected = b'[WARN] motion-tracker BLE session ended: out of memory\n'
        qualify.check_rejection(expected, True, False)
        for console, disconnected, admitted in (
            (b'motion-tracker BLE session ended: not connected', True, False),
            (expected, False, False), (expected, True, True),
        ):
            with self.subTest(console=console, disconnected=disconnected, admitted=admitted):
                with self.assertRaises(AssertionError):
                    qualify.check_rejection(console, disconnected, admitted)

    def test_uart_preserves_exact_order_fresh_seed_and_independent_time_interval(self):
        source = qualify.Source('aiding-first', 45_056)
        query = {'sampled_ns': 100_000_000, 'unix_ms': 1_800_000_000_000}
        source.queries.append(query)
        seed = {'frame': b'fresh time', 'received_ns': 25_100_000_000,
                'unix_ns': 1_800_000_000_001_000_000, 'accuracy_ns': 26_000_000_000}

        def receiver(changed=None, records=None):
            current = {**seed, **(changed or {})}
            records = source.records[0] if records is None else records
            return SimpleNamespace(time_aids=[current], orbit_aids=[{'frame': frame} for frame in records],
                                   aiding_frames=[current['frame'], *records])

        qualify.check_uart(source, receiver())
        for changed in ({'accuracy_ns': 24_000_000_000}, {'accuracy_ns': 48_000_000_000},
                        {'unix_ns': 1_800_000_003_000_000_000}, {'frame': source.body[:32]}):
            with self.subTest(changed=changed), self.assertRaises(AssertionError):
                qualify.check_uart(source, receiver(changed))
        for records in (source.records[0][:-1], list(reversed(source.records[0]))):
            with self.assertRaises(AssertionError):
                qualify.check_uart(source, receiver(records=records))
        qualify.check_uart(source, SimpleNamespace(aiding_frames=[]), rejected=True)
        with self.assertRaisesRegex(AssertionError, 'rejected artifact'):
            qualify.check_uart(source, receiver(), rejected=True)

    def test_event_consumer_distinguishes_source_retirement_and_collector_failure(self):
        events = queue.Queue()
        links = SimpleNamespace(server=SimpleNamespace(events=events), collector_closures=[],
                                collector_samples={})
        scenario = qualify.ExportScenario(links, qualify.Source('export-first', 45_056),
                                         'export-first', {}, False)
        # The relay dial can win the TCP arrival race. Physical collector 2
        # still supplies logical collector 1 to the unchanged export helper.
        sample = {'imu': ['live', 'live'], 'gnss': {'state': 'live',
                  'lat_deg': 48.1173, 'lon_deg': -11.5166667}}
        for event in ((1, 'secure', None), (2, 'secure', None),
                      (2, 'frame', (b'frame', sample)), (1, 'finished', None)):
            events.put(event)
        self.assertTrue(links.collector_live(1))
        self.assertEqual(scenario.secure, {2})
        self.assertEqual(scenario.collector_connection, 2)
        self.assertEqual(links.collector_samples, {1: sample})
        self.assertEqual(links.collector_closures, [])
        events.put((2, 'closed', 'injected'))
        self.assertFalse(links.collector_live(1))
        self.assertEqual(links.collector_closures, [(2, 'injected')])
        events.put((None, 'invalid', 'wrong NXA1'))
        with self.assertRaisesRegex(AssertionError, 'fixture protocol failure'):
            links.collector_live(1)

    def test_expected_rejection_mode_cannot_mask_candidate_or_reverse_order_failure(self):
        valid = qualify.arguments(['image', '--artifact-limit', '65536', '--case', 'aiding-first',
                                   '--expect-export-rejection'])
        self.assertTrue(valid.expect_export_rejection)
        for extra in ([], ['--artifact-limit', '65536'],
                      ['--artifact-limit', '65536', '--case', 'export-first']):
            with contextlib.redirect_stderr(io.StringIO()), self.assertRaises(SystemExit):
                qualify.arguments(['image', '--expect-export-rejection', *extra])


class ExportAdmissionTests(unittest.IsolatedAsyncioTestCase):
    async def test_readiness_never_precedes_the_existing_export_record_validation(self):
        # Run the exact helper without importing optional Bluetooth/QEMU peers.
        tree = ast.parse((qualify.ROOT / 'tests/nuttx-std/tracker-sim/coexist.py').read_text())
        scenario = next(node for node in tree.body if isinstance(node, ast.ClassDef) and node.name == 'Scenario')
        method = next(node for node in scenario.body if isinstance(node, ast.AsyncFunctionDef)
                      and node.name == 'export_window')
        scope = {'asyncio': asyncio, 'time': time, 'EXPORT_SAMPLES_PER_MINUTE': 6000, 'EXPORT_FAULTS': ()}
        exec(compile(ast.Module(body=[method], type_ignores=[]), 'coexist.py', 'exec'), scope)

        class StopAfterBatch(Exception):
            pass

        class Stream:
            scales = (1, 1)

            def __init__(self, utc):
                self.utc, self.read = utc, False
                self.tls = SimpleNamespace(write=lambda _: None)

            async def sample(self):
                reading = {'utc_ms': 1100, 'received_ms': 100}
                return {'export_version': 2, 'imu': [reading, reading], 'gnss': reading}

            async def export_record(self):
                if self.read:
                    raise StopAfterBatch()
                self.read = True
                return [(1, 1, 100, self.utc, (-1, 0, 1))], 33

        for utc, expected in ((1100, True), (1101, False)):
            event = asyncio.Event()
            with self.assertRaises(ExceptionGroup):
                await scope['export_window'](SimpleNamespace(), SimpleNamespace(ble_link=SimpleNamespace()),
                                             Stream(utc), 6000, None, asyncio.Event(), admitted=event)
            self.assertEqual(event.is_set(), expected)


if __name__ == '__main__':
    unittest.main()
