import asyncio
import base64
from dataclasses import replace
import io
import json
from pathlib import Path
from queue import Queue
import tempfile
import struct
from types import SimpleNamespace
import unittest
from unittest.mock import AsyncMock, Mock, call, patch

from bumble.hci import HCI_Reset_Command
from coexist import (HEAP_PEAK_BUDGET, HEAP_SAMPLE_COUNT, STACK_GUARD_ASSERTION, HeapRow, OutageStamp, Scenario,
                     REQUEST_FIELDS, ALLOCATION_FREE_WORKERS, ESTABLISHED_ALLOCATION_FREE_WORKERS, allocation_delta,
                     check_capture_capacity, check_dashboard_gap, check_export_lag, check_heap_rows,
                     export_duration_met, export_rates, read_active_heap, stop_stack_monitor, validate_active_heaps,
                     validate_tracker_heap_cycles)
from dashboard import (BluetoothLink, Guest, GuestFaultError, H4Controller, Qmp,
                       WIDTH, HEIGHT, psram_arguments, resume_guest, retain_failure)
from qtest import QTestMemory, RamUart
from run import TERMINATE_ID, control
from sensors import NeoM9n, check_no_fix_window
# Keep the existing CI entry point; these also run without BLE dependencies.
from test_fusion_playback import FusionPlaybackTests
from test_stack_headroom import StackHeadroomTests


class SourceOutageTests(unittest.TestCase):
    def test_receiver_outage_requires_stale_position_and_live_imus(self):
        live = {"v": 1, "imu": [
            {"state": "live", "accel_mps2": [-1, 0, 0]},
            {"state": "live", "accel_mps2": [1, 0, 0]},
        ], "gnss": {"state": "live"}}
        stale = {**live, "gnss": {"state": "stale"}}
        check_no_fix_window([live, stale, live])
        for invalid in ([live], [live, stale, {**live, "gnss": {"state": "fault"}}],
                        [live, {**stale, "imu": [{"state": "fault"}, live["imu"][1]]}]):
            with self.subTest(samples=invalid), self.assertRaises(AssertionError):
                check_no_fix_window(invalid)


class MemoryConfigTests(unittest.TestCase):
    def test_qemu_memory_matches_the_effective_firmware_config(self):
        with tempfile.TemporaryDirectory() as directory:
            image = Path(directory) / 'nuttx.merged.bin'
            config = image.with_name('.config')
            with self.assertRaisesRegex(ValueError, 'Missing firmware configuration'):
                psram_arguments(image)
            config.write_text('')
            with self.assertRaisesRegex(ValueError, 'Missing ESP32-S3 PSRAM setting'):
                psram_arguments(image)
            config.write_text('# CONFIG_ESP32S3_SPIRAM is not set\n')
            self.assertEqual(psram_arguments(image), [])
            config.write_text('CONFIG_ESP32S3_SPIRAM=y\nCONFIG_ESP32S3_SPIRAM_SIZE=8388608\n')
            self.assertEqual(psram_arguments(image), ['-m', '8M'])
            config.write_text('CONFIG_ESP32S3_SPIRAM=y\n')
            with self.assertRaisesRegex(ValueError, 'PSRAM size'):
                psram_arguments(image)
            config.unlink()
            image.with_name('resolved.config').write_text(
                'CONFIG_ESP32S3_SPIRAM=y\nCONFIG_ESP32S3_SPIRAM_SIZE=8388608\n')
            self.assertEqual(psram_arguments(image), ['-m', '8M'])


class HeapRecoveryTests(unittest.TestCase):
    def heaps(self):
        return {'Kmem': HeapRow(200_000, 16_000, 184_000, 25_000, 183_500, 20, 3),
                'Umem': HeapRow(8_000_000, 200_000, 7_800_000, 290_000, 7_785_000, 30, 4)}

    def test_joined_recovery_rejects_retention_fragmentation_and_peak_budget_overrun(self):
        warm = self.heaps()
        higher_peak = {**warm, 'Umem': replace(warm['Umem'], maxused=290_008)}
        validate_tracker_heap_cycles(warm, warm, [warm, higher_peak, higher_peak])
        with self.assertRaisesRegex(AssertionError, 'distinct SRAM and PSRAM'):
            check_heap_rows({'Umem': warm['Umem']})
        for name, change, message in (
            ('Kmem', {'used': 16_064, 'free': 183_936}, 'live heap drift'),
            ('Umem', {'maxfree': 7_699_999}, 'largest free block'),
            ('Kmem', {'nfree': 4}, 'free block count'),
            ('Umem', {'nused': 31}, 'retained block count'),
            ('Kmem', {'maxused': HEAP_PEAK_BUDGET['Kmem'] + 1}, 'exceeds .* budget'),
            ('Umem', {'maxused': HEAP_PEAK_BUDGET['Umem'] + 1}, 'exceeds .* budget'),
        ):
            with self.subTest(name=name, change=change), self.assertRaisesRegex(AssertionError, message):
                validate_tracker_heap_cycles(warm, warm, [{**warm, name: replace(warm[name], **change)}])

    def test_active_windows_allow_transient_layout_but_detect_retention(self):
        warm = self.heaps()
        busy = {**warm, 'Kmem': replace(warm['Kmem'], used=16_128, free=183_872, nused=21)}
        reference = [warm, busy, warm, busy, warm]
        active = {**busy, 'Kmem': replace(busy['Kmem'], maxfree=183_400, nfree=5),
                  'Umem': replace(warm['Umem'], used=200_008, free=7_799_992, nfree=5)}
        validate_active_heaps(reference, [[active] * HEAP_SAMPLE_COUNT])
        for name, change, message in (
            ('Kmem', {'used': 25_001, 'free': 174_999, 'maxused': 25_001, 'maxfree': 174_999},
             'retained heap exceeds warm peak'),
            ('Umem', {'maxfree': 7_779_511}, 'active scattered free space'),
            ('Umem', {'nused': 31}, 'used block count regressed'),
        ):
            sample = {**active, name: replace(active[name], **change)}
            with self.subTest(change=change), self.assertRaisesRegex(AssertionError, message):
                validate_active_heaps(reference, [[sample] * HEAP_SAMPLE_COUNT])


class HeapObservationTests(unittest.IsolatedAsyncioTestCase):
    async def test_waits_for_native_snapshot_and_decodes_both_heaps(self):
        k = (200_000, 60_000, 140_000, 100_000, 130_000, 20, 3)
        u = (8_000_000, 200_000, 7_800_000, 400_000, 7_700_000, 30, 4)
        memory = SimpleNamespace(addresses={'tracker_heap_request': 0x100},
                                 word=AsyncMock(side_effect=[0, 0, 1]), write_word_at=AsyncMock(),
                                 read=AsyncMock(return_value=struct.pack('<14I', *k, *u)))
        self.assertEqual(await read_active_heap(memory), {'Kmem': HeapRow(*k), 'Umem': HeapRow(*u)})
        memory.write_word_at.assert_awaited_once_with(0x100, 1)
        memory.read.assert_awaited_once_with('tracker_heap_rows', 56)


class QTestMemoryTests(unittest.IsolatedAsyncioTestCase):
    async def test_reads_a_complete_rgb565_frame(self):
        size = WIDTH * HEIGHT * 2
        frame = bytes(range(256)) * (size // 256)
        requests = []

        async def reply(reader, writer):
            try:
                requests.append(await reader.readline())
                writer.write(b'OK ' + base64.b64encode(frame) + b'\n')
                await writer.drain()
            finally:
                writer.close()
                await writer.wait_closed()

        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / 'qtest'
            server = await asyncio.start_unix_server(reply, path)
            async with server:
                memory = await QTestMemory.connect(path, {'tracker_panel_rgb565': 0x100}, size)
                try:
                    self.assertEqual(await memory.read('tracker_panel_rgb565', size), frame)
                finally:
                    memory.writer.close()
                    await memory.writer.wait_closed()
            self.assertEqual(requests, [f'b64read 0x100 {size}\n'.encode()])


class RamUartTests(unittest.IsolatedAsyncioTestCase):
    async def test_wraparound_and_publish_offsets_after_data(self):
        def data_reply(data):
            return b'OK ' + base64.b64encode(data) + b'\n'

        reader = SimpleNamespace(readline=AsyncMock(side_effect=[
            data_reply(struct.pack('<II', 2, 6)), data_reply(b'ab'), b'OK\n',
            data_reply(struct.pack('<II', 7, 7)), b'OK\n', b'OK\n',
            data_reply(struct.pack('<II', 2, 0)), data_reply(b'cd'), b'OK\n',
            data_reply(struct.pack('<II', 0, 0)), b'OK\n', b'OK\n',
        ]))
        writer = Mock()
        uart = RamUart(QTestMemory(reader, writer, {}), 0x100, 8)
        uart.on_packet(b'xyz')
        with self.assertRaisesRegex(AssertionError, 'staging buffer'):
            uart.on_packet(bytes(14))
        received = []
        self.assertEqual(await uart.exchange(received.append), 2)
        self.assertEqual(await uart.exchange(received.append), 2)
        self.assertEqual(received, [b'ab', b'cd'])
        self.assertFalse(uart.inbound)
        self.assertEqual(writer.write.call_args_list, [call(command + b'\n') for command in (
            b'b64read 0x108 8', b'b64read 0x106 2', b'writel 0x10c 0x0',
            b'b64read 0x118 8', b'b64write 0x117 1 eA==', b'writel 0x118 0x0',
            b'b64read 0x108 8', b'b64read 0x100 2', b'writel 0x10c 0x2',
            b'b64read 0x118 8', b'b64write 0x110 2 eXo=', b'writel 0x118 0x2',
        )])


class StackMonitorRetirementTests(unittest.IsolatedAsyncioTestCase):
    async def test_waits_for_task_retirement_after_stop_message(self):
        guest = SimpleNamespace(buffer=bytearray(), wait_text=AsyncMock())
        results = iter((b'0', b'1'))

        def command(text):
            if text == 'stackmonitor_stop':
                guest.buffer.extend(b'Stack Monitor: Stopped: 42\nnsh>\nStack Monitor: Stopped: 42\n')
            elif text == 'echo monitor-present:$?':
                guest.buffer.extend(b'\nmonitor-present:' + next(results) + b'\nnsh>')
            else:
                guest.buffer.extend(b'\nnsh>')

        guest.command = Mock(side_effect=command)
        await stop_stack_monitor(guest)
        self.assertEqual(guest.command.call_args_list, [
            call('stackmonitor_stop'), call('test -d /proc/42'),
            call('echo monitor-present:$?'), call('test -d /proc/42'),
            call('echo monitor-present:$?'),
        ])


class BluetoothLinkTests(unittest.IsolatedAsyncioTestCase):
    async def test_paced_packet_cannot_enter_a_replacement_connection(self):
        link = BluetoothLink()
        connection = object()
        sender = SimpleNamespace(le_connections={'phone': connection})
        peer = Mock()
        deadline = asyncio.get_running_loop().time()
        link.deliver_notification(deadline, sender, 'phone', connection, peer, 'tracker', 'LE', b'old')
        peer.on_link_acl_data.assert_called_once_with('tracker', 'LE', b'old')
        sender.le_connections['phone'] = object()
        link.deliver_notification(deadline, sender, 'phone', connection, peer, 'tracker', 'LE', b'stale')
        peer.on_link_acl_data.assert_called_once_with('tracker', 'LE', b'old')


class StackGuardTests(unittest.TestCase):
    def test_guard_assertion_identifies_the_console_on_one_or_two_cores(self):
        for task in (b'task', b'task(CPU0)', b'task(CPU1)'):
            with self.subTest(task=task):
                prefix = b'Assertion failed stack margin overwritten: at file: :0 ' + task + b': '
                self.assertIsNotNone(STACK_GUARD_ASSERTION.search(prefix + b'tracker_sim_init'))
                self.assertIsNone(STACK_GUARD_ASSERTION.search(prefix + b'motion_tracker'))


class ExportQualificationTests(unittest.TestCase):
    def test_capture_capacity_uses_the_admitted_retention_and_burst(self):
        check_capture_capacity(246, 992)
        check_capture_capacity(700, 992)
        for peak, capacity in ((246, 512), (246, 982), (246, 1023), (992, 992), (993, 992)):
            with self.subTest(peak=peak, capacity=capacity), self.assertRaises(AssertionError):
                check_capture_capacity(peak, capacity)

    def test_source_clock_detects_stalled_or_unrecovered_export(self):
        snapshot = {'v': 1, 'imu': [
            {'state': 'live', 'received_ms': 10_000, 'accel_mps2': [-1]},
            {'state': 'live', 'received_ms': 10_000, 'accel_mps2': [1]},
        ], 'gnss': {'state': 'live', 'received_ms': 9_500,
                    'lat_deg': 48.1173, 'lon_deg': -11.5166667}}
        latest = [(1, 6_000), (1, 6_000), (1, 6_000)]
        self.assertEqual(check_export_lag(snapshot, latest), [4000, 4000, 3500])
        with self.assertRaisesRegex(AssertionError, 'exceeded 4500 ms'):
            check_export_lag(snapshot, [latest[0], (1, 5499), latest[2]])
        with self.assertRaisesRegex(AssertionError, 'exceeded 1000 ms'):
            check_export_lag(snapshot, latest, 1000)
        self.assertEqual(check_export_lag(snapshot, [(2, 10_010), (2, 10_010), (2, 9_500)], 1000), [0, 0, 0])

    def test_dashboard_deadline_is_measured_in_source_time(self):
        self.assertEqual(check_dashboard_gap(0, [1000, 5000, 6000], 6500), 4000)
        with self.assertRaisesRegex(AssertionError, 'source time'):
            check_dashboard_gap(0, [1000, 5500, 6000], 6500)

    def test_full_rate_requires_counts_and_source_duration(self):
        first = [100, 100, 500]
        counts = [6000, 6000, 120]
        latest = [(6000, 60090), (6000, 60090), (120, 60000)]
        self.assertTrue(export_duration_met(6000, counts, first, latest))
        self.assertFalse(export_duration_met(6000, [6000, 6000, 1], first, latest))
        self.assertFalse(export_duration_met(6000, counts, first, [(6000, 30000), *latest[1:]]))
        self.assertEqual(export_rates([150, 150, 3], [1500, 1500, 1500]), [100, 100, 2])
        with self.assertRaises(AssertionError):
            export_rates([150, 150, 3], [1500, 3000, 1500])

    def test_repeated_modem_outages_require_ack_and_fresh_dial(self):
        modem = Mock()
        stamp = OutageStamp(modem, Mock(), 1234)
        stamp.dials = 2
        stamp.data_mode = stamp.ipcp = True
        for cycle in range(3):
            with self.subTest(cycle=cycle):
                stamp.hold = True
                stamp.terminate_link()
                with self.assertRaises(AssertionError):
                    stamp.terminate_link()
                stamp.receive(control(0xc021, 6, TERMINATE_ID))
                self.assertTrue(stamp.terminate_ack)
                old_dial = stamp.dials
                stamp.data_mode = False
                stamp.command(b'ATD*99#')
                self.assertEqual(stamp.denied, cycle + 1)
                self.assertFalse(stamp.data_mode)
                stamp.hold = False
                stamp.command(b'ATD*99#')
                self.assertEqual(stamp.dials, old_dial + 2)
                self.assertTrue(stamp.data_mode)
                self.assertFalse(stamp.ipcp)
                stamp.ipcp = True

    def test_collector_protocol_failure_is_not_ignored(self):
        server = SimpleNamespace(events=Queue())
        server.events.put((1, 'invalid', 'incorrect sensor frame'))
        scenario = Scenario(server, None, None)
        with self.assertRaisesRegex(AssertionError, 'incorrect sensor frame'):
            scenario.collector_live(1)


class StartupDiagnosticsTests(unittest.IsolatedAsyncioTestCase):
    async def test_console_reports_preserve_receiver_fix_options(self):
        for options in ({}, {'replay': True, 'utc': None, 'valid_fix': False}):
            with self.subTest(options=options):
                stdout = asyncio.StreamReader()
                wire = Mock()
                guest = Guest(SimpleNamespace(stdout=stdout), io.BytesIO())
                guest.gnss = NeoM9n(wire)
                guest.gnss.rate = 1
                guest.moving_fix = options
                stdout.feed_data(b'{"v":1,"gnss":{"state":"waiting"}}\n')
                stdout.feed_eof()
                await guest.read_console()
                wire.sendall.assert_called_once_with(NeoM9n.fix_packet(500, **options))

    async def test_first_fatal_exception_stops_without_waiting_for_eof(self):
        stdout = asyncio.StreamReader()
        log = io.BytesIO()
        guest = Guest(SimpleNamespace(stdout=stdout), log)
        reader = asyncio.create_task(guest.read_console())
        prefix = b'xtensa_debug_handler: Unhandled debug cause '
        stdout.feed_data(b'normal startup\r\n' + prefix + b'0x')
        await asyncio.sleep(0)
        self.assertFalse(reader.done())
        stdout.feed_data(b'8\r\n' + prefix + b'4\r\n')
        with self.assertRaisesRegex(GuestFaultError, 'Unhandled debug cause 0x8$'):
            await asyncio.wait_for(reader, 1)
        self.assertEqual(log.getvalue(), b'normal startup\r\n' + prefix + b'0x8\r\n' + prefix + b'4\r\n')
        self.assertIn(prefix + b'0x8\n', guest.buffer)

    async def test_normal_console_and_expected_guard_diagnostics_continue(self):
        stdout = asyncio.StreamReader()
        guest = Guest(SimpleNamespace(stdout=stdout), io.BytesIO())
        stdout.feed_data(
            b'nsh> echo stack-guard-control\r\n'
            b'dump_assert_info: Assertion failed stack margin overwritten: task: tracker_sim_init\r\n'
            b'example: xtensa_debug_handler: Unhandled debug cause 0x8\r\n'
            b'{"v":1,"sample":42}\r\n')
        stdout.feed_eof()
        await guest.read_console()
        self.assertEqual(guest.samples, [{'v': 1, 'sample': 42}])

    async def test_split_failure_line_preserves_stage_and_hci_progress(self):
        stdout = asyncio.StreamReader()
        guest = Guest(SimpleNamespace(stdout=stdout), io.BytesIO())
        guest.controller = H4Controller('test')
        guest.controller.on_packet(bytes(HCI_Reset_Command()))
        reader = asyncio.create_task(guest.read_console())
        stdout.feed_data(b'tracker simulator initialization failed: -5')
        await asyncio.sleep(0)
        self.assertFalse(reader.done())
        stdout.feed_data(b' (register H4 controller)\r\n')
        stdout.feed_eof()
        with self.assertRaisesRegex(
            RuntimeError, r'-5 \(register H4 controller\)\nH4 startup: command 0x0c03, complete 0x0c03'
        ):
            await reader


class QmpWriter:
    def __init__(self):
        self.requests = []
        self.closed = False

    def write(self, value):
        self.requests.append(json.loads(value))

    async def drain(self):
        pass

    def close(self):
        self.closed = True

    async def wait_closed(self):
        pass


class QmpDiagnosticsTests(unittest.IsolatedAsyncioTestCase):
    async def test_resume_retains_the_session_and_matches_response_ids(self):
        reader, writer = asyncio.StreamReader(), QmpWriter()
        for reply in [
            {'QMP': {'version': {'qemu': {'major': 9, 'minor': 0, 'micro': 0}}}},
            {'return': {}, 'id': 1},
            {'event': 'RESUME'},
            {'return': 'stale reply', 'id': 1},
            {'return': {}, 'id': 2},
        ]:
            reader.feed_data(json.dumps(reply).encode() + b'\n')
        with patch('dashboard.asyncio.open_unix_connection', AsyncMock(return_value=(reader, writer))):
            monitor = await resume_guest(Path('unused'))
        self.assertFalse(writer.closed)
        self.assertEqual(writer.requests, [
            {'execute': 'qmp_capabilities', 'id': 1},
            {'execute': 'cont', 'id': 2},
        ])
        await monitor.close()
        self.assertTrue(writer.closed)

    async def test_command_rejects_errors_eof_and_an_unresponsive_monitor(self):
        reader = asyncio.StreamReader()
        monitor = Qmp(reader, QmpWriter(), {})
        reader.feed_data(b'{"error":{"desc":"unsupported"},"id":1}\n')
        with self.assertRaisesRegex(RuntimeError, 'unsupported'):
            await monitor.command('stop')
        reader.feed_eof()
        with self.assertRaisesRegex(EOFError, 'QMP closed'):
            await monitor.command('stop')
        monitor = Qmp(asyncio.StreamReader(), QmpWriter(), {})
        with self.assertRaises(TimeoutError):
            await monitor.command('stop', timeout=0.01)

    async def test_failure_stops_guest_and_retains_both_cores(self):
        monitor = SimpleNamespace(
            greeting={'version': {'qemu': {'major': 9}}},
            command=AsyncMock(side_effect=[{}, 'EPC6=42001234 DEBUGCAUSE=00000008', 'PC=40000400']),
        )
        error = TimeoutError('complete panel frame')
        with tempfile.TemporaryDirectory() as folder:
            path = Path(folder) / 'tiles.log'
            await retain_failure(monitor, error, path, Path('firmware/nuttx.merged.bin'))
            report = json.loads(path.with_suffix('.failure.json').read_text())
        self.assertEqual(report['failure'], {'type': 'TimeoutError', 'message': 'complete panel frame'})
        self.assertTrue(report['stopped'])
        self.assertEqual(report['elf'], 'firmware/nuttx')
        self.assertEqual(report['registers'], {'0': 'EPC6=42001234 DEBUGCAUSE=00000008', '1': 'PC=40000400'})
        self.assertEqual(report['diagnostic_errors'], [])
        self.assertEqual(monitor.command.call_args_list, [
            call('stop'),
            call('human-monitor-command', {'command-line': 'info registers', 'cpu-index': 0}),
            call('human-monitor-command', {'command-line': 'info registers', 'cpu-index': 1}),
        ])
        self.assertEqual(error.args, ('complete panel frame',))

    async def test_partial_diagnostics_do_not_hide_the_original_failure(self):
        monitor = SimpleNamespace(greeting={}, command=AsyncMock(side_effect=[
            TimeoutError('stop response'), RuntimeError('core unavailable'), 'EPC6=42005678',
        ]))
        error = AssertionError('map sample missing')
        with tempfile.TemporaryDirectory() as folder:
            path = Path(folder) / 'tiles.log'
            await retain_failure(monitor, error, path, Path('firmware/nuttx.merged.bin'))
            report = json.loads(path.with_suffix('.failure.json').read_text())
        self.assertFalse(report['stopped'])
        self.assertEqual(report['registers'], {'1': 'EPC6=42005678'})
        self.assertEqual(len(report['diagnostic_errors']), 2)
        self.assertEqual(error.args, ('map sample missing',))

    async def test_fatal_console_error_survives_failed_snapshot(self):
        monitor = SimpleNamespace(greeting={}, command=AsyncMock(side_effect=TimeoutError('monitor')))
        error = GuestFaultError('xtensa_debug_handler: Unhandled debug cause 0x8')
        with tempfile.TemporaryDirectory() as folder:
            path = Path(folder) / 'tiles.log'
            await retain_failure(monitor, error, path, Path('firmware/nuttx.merged.bin'))
            report = json.loads(path.with_suffix('.failure.json').read_text())
        self.assertEqual(report['failure'], {'type': 'GuestFaultError', 'message': str(error)})
        self.assertFalse(report['stopped'])
        self.assertEqual(len(report['diagnostic_errors']), 3)

    async def test_unavailable_session_and_artifact_write_keep_original_error(self):
        error = TimeoutError('original startup failure')
        with tempfile.TemporaryDirectory() as folder:
            path = Path(folder) / 'tiles.log'
            await retain_failure(None, error, path, Path('firmware/nuttx.merged.bin'))
            report = json.loads(path.with_suffix('.failure.json').read_text())
        self.assertIsNone(report['qmp'])
        self.assertEqual(report['registers'], {})
        self.assertTrue(report['diagnostic_errors'])
        with patch.object(Path, 'write_text', side_effect=OSError('storage unavailable')):
            await retain_failure(None, error, Path('tiles.log'), Path('firmware/nuttx.merged.bin'))
        self.assertIn('storage unavailable', error.__notes__[-1])
        self.assertEqual(error.args, ('original startup failure',))


class AllocationWindowTests(unittest.TestCase):
    def test_native_requests_are_accounted_and_steady_workers_must_stay_at_zero(self):
        before = dict.fromkeys(REQUEST_FIELDS, 3)
        after = {**before, 'Kmem': 12, 'Umem': 10, 'tracker-comms': 7, 'other': 9}
        self.assertEqual(allocation_delta(before, after, zero_workers=ALLOCATION_FREE_WORKERS)['tracker-comms'], 4)
        for name in ('tracker-comms', 'BT_HCI_Tx', 'BT_Conn_Tx'):
            with self.subTest(name=name), self.assertRaisesRegex(AssertionError, name):
                allocation_delta(before, {**before, name: 4}, zero_workers=ESTABLISHED_ALLOCATION_FREE_WORKERS)
        allocation_delta(before, {**after, 'tracker-comms': before['tracker-comms']},
                         zero_workers=ESTABLISHED_ALLOCATION_FREE_WORKERS)
        for name in ('imu-acquire', 'gnss-acquire', 'fusion-service', 'touch', 'motion_tracker', 'cellular'):
            with self.subTest(name=name), self.assertRaisesRegex(AssertionError, name):
                allocation_delta(before, {**after, name: 4}, zero_workers=ALLOCATION_FREE_WORKERS)
        with self.assertRaisesRegex(AssertionError, 'backward'):
            allocation_delta(before, {**after, 'Kmem': 1})
        with self.assertRaisesRegex(AssertionError, 'missing'):
            allocation_delta(before, {'Kmem': 9})
