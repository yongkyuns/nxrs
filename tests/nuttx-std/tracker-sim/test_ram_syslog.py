"""Independent controls for the QEMU RAMLOG delivery oracle."""
from contextlib import nullcontext
from io import BytesIO, StringIO
from queue import Queue
import struct
from types import SimpleNamespace
import unittest
from unittest.mock import AsyncMock, patch

from ram_syslog import MARKERS, NATIVE, RUST, Witness, check_console, qualify
from persistent_logs import read_ramlog
from upload import Receive


class RamLogSnapshotTests(unittest.IsolatedAsyncioTestCase):
    async def test_wrap_and_observation_cursor(self):
        raw = struct.pack('<II', 0x12345678, 12) + b'ijklefgh'
        memory = SimpleNamespace(read=AsyncMock(return_value=raw))
        self.assertEqual(await read_ramlog(memory, len(raw)), (12, b'efghijkl'))
        self.assertEqual(await read_ramlog(memory, len(raw), since=9), (12, b'jkl'))
        self.assertEqual(await read_ramlog(memory, len(raw), since=12), (12, b''))
        memory.read.assert_awaited_with('g_sysbuffer', len(raw))


def chunk(seq, payload):
    return {'kind': 'syslog', 'seq': seq, 'hex': payload.hex()}


def receiver(raw):
    """Run the actual collector handler without sockets, TLS or worker threads."""
    secure = SimpleNamespace(version=lambda: 'TLSv1.3', settimeout=lambda _: None,
                             makefile=lambda _: BytesIO(raw))
    server = SimpleNamespace(
        lock=nullcontext(), connections=0, events=Queue(), idle_timeout=3,
        close_first=False, server_address=('unused', 0),
        context=SimpleNamespace(wrap_socket=lambda *a, **kw: nullcontext(secure)),
    )
    handler = object.__new__(Receive)
    handler.server = server
    handler.request = SimpleNamespace(settimeout=lambda _: None)
    return handler, server


def check_events(server, *, reject):
    """Exercise the real RAMLOG owner until its independent console checks."""
    class EventsChecked(Exception):
        pass

    wire = SimpleNamespace(settimeout=lambda _: None, fileno=lambda: 0)
    capture = SimpleNamespace(open=lambda *a, **kw: StringIO())
    # The queued collector events are the only input. Stop before unrelated
    # sensor/device outcome checks; no select, device or process operation runs.
    with patch('upload.TcpStamp'), patch('sensors.NeoM9n'), \
            patch('ram_syslog.select.select', return_value=([], [], [])), \
            patch('ram_syslog.check_console', side_effect=EventsChecked):
        try:
            qualify(SimpleNamespace(stdout=wire), wire, wire,
                    bytearray(b'\nNXRS_STATUS_0\n'), None, wire, server,
                    'unused', reject, 1, capture)
        except EventsChecked:
            return


class WitnessTests(unittest.TestCase):
    def test_all_markers_required_and_split_chunks(self):
        witness = Witness()
        for seq, marker in enumerate(MARKERS):
            witness.accept(1, chunk(2 * seq, marker[:7]))
            self.assertFalse(witness.has(1, marker))
            witness.accept(1, chunk(2 * seq + 1, marker[7:]))
        self.assertTrue(witness.has(1, *MARKERS))
        self.assertFalse(witness.has(2, *MARKERS))

    def test_never_join_sessions_or_missing_chunk(self):
        witness = Witness()
        witness.accept(1, chunk(1, NATIVE[:7]))
        witness.accept(2, chunk(2, NATIVE[7:]))
        witness.accept(1, chunk(3, NATIVE[7:]))
        self.assertFalse(witness.has(1, NATIVE))
        self.assertFalse(witness.has(2, NATIVE))

    def test_wrapping_sequence_and_unrelated_summary(self):
        witness = Witness()
        witness.accept(1, chunk(2**64 - 1, RUST[:7]))
        witness.accept(1, {'kind': 'summary'})
        witness.accept(1, chunk(0, RUST[7:]))
        self.assertTrue(witness.has(1, RUST))

    def test_wrong_pin_rejects_both_record_types(self):
        for sample in (chunk(0, NATIVE), {'kind': 'summary'}):
            with self.assertRaises(AssertionError):
                Witness(reject=True).accept(1, sample)

    def test_console_markers_are_failures(self):
        check_console(b'nsh>\n{"v":1,"kind":"summary"}\n')
        for marker in (*MARKERS, b'panicked at'):
            with self.assertRaises(AssertionError):
                check_console(b'console\n' + marker)


class CollectorTests(unittest.TestCase):
    def test_non_object_json_reaches_owner_as_invalid(self):
        for raw in (b'[]\n', b'null\n', b'1\n', b'true\n', b'"text"\n'):
            with self.subTest(raw=raw):
                handler, server = receiver(raw)
                with self.assertRaises(AssertionError):
                    handler.handle()
                self.assertEqual(server.events.get_nowait(), (1, 'secure', None))
                connection, event, _ = server.events.get_nowait()
                self.assertEqual((connection, event), (1, 'invalid'))

    def test_mixed_binary_and_json_logs_use_existing_byte_record(self):
        # Independent standard Protobuf bytes: sequence 0, four arbitrary bytes.
        binary = bytes.fromhex('a80108000800120400ff0ac3')
        legacy = b'{"v":1,"kind":"syslog","seq":1,"lost":null,"hex":"6162"}\n'
        handler, server = receiver(binary + legacy + binary[:7])
        handler.handle()
        self.assertEqual(server.events.get_nowait()[1], 'secure')
        self.assertEqual(server.events.get_nowait(), (1, 'syslog', (binary,
            {'v': 1, 'kind': 'syslog', 'seq': 0, 'lost': None, 'hex': '00ff0ac3'})))
        self.assertEqual(server.events.get_nowait()[2][0], legacy)
        self.assertEqual(server.events.get_nowait(), (1, 'partial', 7))

    def test_invalid_protobuf_never_reaches_log_owner(self):
        for raw in (bytes.fromhex('a80205000800120161'),
                    bytes.fromhex('a801070008001201611800'),
                    bytes.fromhex('a80105000800180000')):
            with self.subTest(raw=raw):
                handler, server = receiver(raw)
                with self.assertRaises(ValueError):
                    handler.handle()
                self.assertEqual(server.events.get_nowait()[1], 'secure')
                self.assertEqual(server.events.get_nowait()[1], 'invalid')

    def test_wrong_pin_rejects_partial_application_bytes(self):
        handler, server = receiver(b'{"v":1')
        handler.handle()
        with self.assertRaisesRegex(AssertionError, 'wrong pin'):
            check_events(server, reject=True)

    def test_authenticated_reconnect_may_discard_partial(self):
        handler, server = receiver(b'{"v":1')
        handler.handle()
        check_events(server, reject=False)


if __name__ == '__main__':
    unittest.main()
