import asyncio
import io
import struct
import sys
import threading
from types import SimpleNamespace
import unittest
from unittest.mock import patch

import qualify
from time_aiding import check_seed


class Wire:
    def __init__(self):
        self.sent = []

    def sendall(self, packet):
        self.sent.append(packet)


def request():
    return b'NXA1MGA1\0\0' + (65_536).to_bytes(3, 'big')


class MaximumFixtureTests(unittest.TestCase):
    def test_exact_boundary_contains_valid_frames_and_unique_selected_satellites(self):
        body, records = qualify.maximum_live()
        self.assertEqual(len(body), 65_536)
        offset, initials, ephemerides = 0, 0, []
        while offset < len(body):
            self.assertEqual(body[offset:offset + 3], b'\xb5\x62\x13')
            identifier = body[offset + 3]
            length = int.from_bytes(body[offset + 4:offset + 6], 'little')
            frame = body[offset:offset + 8 + length]
            self.assertEqual(len(frame), length + 8)
            a = b = 0
            for byte in frame[2:-2]:
                a = (a + byte) & 255
                b = (b + a) & 255
            self.assertEqual(frame[-2:], bytes((a, b)))
            payload = frame[6:-2]
            if identifier == 0x40:
                self.assertEqual(len(payload), 24)
                self.assertEqual(payload[:2], b'\x10\0')
                initials += 1
            else:
                self.assertEqual(identifier, 0)
                self.assertEqual(len(payload), 68)
                self.assertEqual(payload[:2], b'\1\0')
                ephemerides.append((payload[2], frame))
            offset += len(frame)
        self.assertEqual(initials, 2029)
        self.assertEqual([sv for sv, _ in ephemerides], list(range(1, 9)))
        self.assertEqual([frame for _, frame in ephemerides], records[0])

    def exercise_source(self, case):
        source, wire, errors = qualify.HeldSource(case), Wire(), []
        source.release.set()

        def reply():
            try:
                source.reply(wire, io.BytesIO(request()), 1)
            except BaseException as error:
                errors.append(error)

        task = threading.Thread(target=reply, daemon=True)
        task.start()
        try:
            self.assertTrue(source.before_header.wait(1))
            self.assertEqual(wire.sent, [])
            source.header_release.set()
            self.assertTrue(source.first_chunk_sent.wait(1))
            self.assertEqual(len(wire.sent), 1)
            self.assertEqual(len(wire.sent[0]), 1024)
            self.assertIsNone(source.queries[0]['sent_ns'])
            source.body_release.set()
            # The original loss case retires this source after its controlled
            # PPP loss; release that independent final wait in this host test.
            source.finish.set()
            task.join(2)
            self.assertFalse(task.is_alive())
            self.assertEqual(errors, [])
            self.assertTrue(all(0 < len(chunk) <= 1024 for chunk in wire.sent))
            packet = b''.join(wire.sent)
            self.assertEqual(packet[:4], b'NXA1')
            self.assertEqual(int.from_bytes(packet[22:26], 'big'), 65_536)
            return source, packet
        finally:
            source.unblock()
            task.join(2)

    def test_maximum_delivery_holds_before_header_and_after_first_bounded_chunk(self):
        source, packet = self.exercise_source('live')
        self.assertEqual(packet[26:], source.body)
        self.assertIsNotNone(source.queries[0]['sent_ns'])
        query = source.queries[0]
        self.assertEqual(query['completed_plaintext_write_bytes'], len(packet))
        self.assertLessEqual(query['first_completed_write_ns'], query['last_completed_write_ns'])
        self.assertLessEqual(query['last_completed_write_ns'], query['sent_ns'])

    def test_failed_send_reports_only_completed_writes_not_planned_payload(self):
        class FailingWire(Wire):
            def sendall(self, packet):
                if self.sent:
                    raise OSError('injected peer closure')
                super().sendall(packet)

        source = qualify.HeldSource('live')
        source.unblock()
        with self.assertRaisesRegex(OSError, 'peer closure'):
            source.reply(FailingWire(), io.BytesIO(request()), 1)
        self.assertEqual(source.queries[0]['completed_plaintext_write_bytes'], 1024)
        self.assertIsNone(source.queries[0]['sent_ns'])

    def test_loss_prefix_uses_bounded_tls_records_and_preserves_unavailable_retry(self):
        source, packet = self.exercise_source('artifact-loss')
        self.assertEqual(packet[26:], source.body[:32_768])
        self.assertIsNotNone(source.queries[0]['partial_ns'])
        wire = Wire()
        source.reply(wire, io.BytesIO(request()), 2)
        reply = b''.join(wire.sent)
        self.assertEqual(len(reply), 26)
        self.assertEqual(reply[4], 1)
        self.assertEqual(reply[10:], bytes(16))
        self.assertEqual(len(source.queries), 2)
        self.assertEqual(source.queries[0]['completed_plaintext_write_bytes'], len(packet))
        self.assertEqual(source.queries[1]['completed_plaintext_write_bytes'], len(reply))

    def test_over_limit_sends_header_only_and_never_waits_for_memory_probe(self):
        source, wire = qualify.HeldSource('artifact-oversize'), Wire()
        source.release.set()
        source.reply(wire, io.BytesIO(request()), 1)
        packet = b''.join(wire.sent)
        self.assertEqual(len(packet), 26)
        self.assertEqual(int.from_bytes(packet[22:26], 'big'), 65_537)
        self.assertFalse(source.before_header.is_set())
        self.assertFalse(source.first_chunk_sent.is_set())


class SeedIntervalTests(unittest.TestCase):
    def test_long_valid_exchange_requires_explicit_artifact_accuracy_ceiling(self):
        query = {'unix_ms': 1_800_000_000_000, 'sampled_ns': 100_000_000}
        aid = {'unix_ns': 1_800_000_000_500_000_000,
               'received_ns': 25_100_000_000, 'accuracy_ns': 26_000_000_000}
        with self.assertRaises(AssertionError):
            check_seed(aid, query)
        check_seed(aid, query, max_accuracy_ns=qualify.MemoryScenario.artifact_max_accuracy_ns)
        for changed in ({'accuracy_ns': 24_000_000_000},
                        {'accuracy_ns': 48_000_000_000},
                        {'unix_ns': 1_800_000_003_000_000_000},
                        {'unix_ns': 1_799_999_999_999_000_000},
                        {'unix_ns': 0},
                        {'received_ns': 99_999_999}):
            with self.subTest(changed=changed), self.assertRaises(AssertionError):
                check_seed({**aid, **changed}, query,
                           max_accuracy_ns=qualify.MemoryScenario.artifact_max_accuracy_ns)


class ArtifactObservationTests(unittest.IsolatedAsyncioTestCase):
    async def test_delayed_uart_completion_uses_only_the_maximum_fixture_override(self):
        # Virtual time: the old 10 s gate rejects a valid delayed delivery, the
        # maximum fixture observes it, and its own 75 s deadline still expires.
        for maximum, delivery_second, expected_elapsed in ((False, 20, 10),
                                                           (True, 20, 20),
                                                           (True, 76, 75)):
            with self.subTest(maximum=maximum, delivery_second=delivery_second):
                guest = SimpleNamespace(gnss=SimpleNamespace(orbit_aids=[]))
                scenario = (qualify.MemoryScenario(None, qualify.HeldSource('live'), None, [])
                            if maximum else qualify.Scenario(None, None, None))
                scenario.poll = lambda: True
                elapsed = 0

                async def virtual_wait(predicate, label, timeout=10):
                    nonlocal elapsed
                    while not predicate():
                        if elapsed >= timeout:
                            raise TimeoutError(label)
                        elapsed += 1
                        if elapsed == delivery_second:
                            guest.gnss.orbit_aids.append('independent UART observation')

                dashboard = SimpleNamespace(wait_until=virtual_wait)
                with patch.dict(sys.modules, {'dashboard': dashboard}):
                    if delivery_second > expected_elapsed:
                        with self.assertRaisesRegex(TimeoutError, 'complete selected orbital frames'):
                            await scenario.wait_for_orbits(guest, 1)
                    else:
                        await scenario.wait_for_orbits(guest, 1)
                self.assertEqual(elapsed, expected_elapsed)
        # An override must not mutate the default small-corpus budgets.
        self.assertEqual(qualify.Scenario.artifact_completion_timeout, 10)
        self.assertEqual(qualify.Scenario.artifact_max_accuracy_ns, 15_000_000_000)
        self.assertEqual(qualify.Scenario.artifact_frames, 60)


VALUES = (400_000, 100_000, 300_000, 120_000, 100_000, 40, 5)


class Panel:
    addresses = {'tracker_heap_request': 0x1000}

    def __init__(self, *, pending=False, tear=False):
        self.request, self.ack = int(pending), 0
        self.tear = tear
        self.polls = 0

    async def word(self, name):
        if name == 'tracker_heap_request':
            return self.request
        self.polls += 1
        if self.polls >= 3:
            self.ack = self.request
        return self.ack

    async def query(self, command):
        self.request = int(command.split()[-1])

    async def read(self, name, count):
        assert name == 'tracker_heap_values' and count == 28
        if self.tear:
            self.ack += 1
            self.request += 1
        return struct.pack('<7I', *VALUES)


class NativeSnapshotTests(unittest.IsolatedAsyncioTestCase):
    async def test_snapshot_waits_for_acknowledged_generation(self):
        panel = Panel()
        self.assertEqual(await qualify.heap_snapshot(panel), qualify.HeapRow(*VALUES))
        self.assertGreaterEqual(panel.polls, 4)

    async def test_pending_or_changed_generation_is_not_accepted(self):
        with self.assertRaisesRegex(AssertionError, 'already pending'):
            await qualify.heap_snapshot(Panel(pending=True))
        with self.assertRaisesRegex(AssertionError, 'changed while read'):
            await qualify.heap_snapshot(Panel(tear=True))

    def test_lifetime_max_is_not_mistaken_for_instantaneous_allocation(self):
        before = qualify.HeapRow(*VALUES)
        high_old_peak = qualify.HeapRow(400_000, 100_000, 300_000, 300_000, 100_000, 40, 5)
        with self.assertRaisesRegex(AssertionError, 'not established'):
            qualify.allocated_delta(before, high_old_peak)
        held = qualify.HeapRow(400_000, 165_544, 234_456, 165_544, 80_000, 41, 5)
        self.assertEqual(qualify.allocated_delta(before, held), 65_544)

    def test_inconsistent_or_truncated_native_snapshot_fails(self):
        with self.assertRaises(struct.error):
            qualify.decode_heap(bytes(27))
        for changed in ((400_000, 100_000, 299_999, 120_000, 100_000, 40, 5),
                        (400_000, 100_000, 300_000, 99_999, 100_000, 40, 5),
                        (400_000, 100_000, 300_000, 120_000, 300_001, 40, 5)):
            with self.assertRaises(AssertionError):
                qualify.decode_heap(struct.pack('<7I', *changed))


if __name__ == '__main__':
    unittest.main()
