import asyncio
import io
import json
from pathlib import Path
import tempfile
from types import SimpleNamespace
import unittest
from unittest.mock import AsyncMock, call, patch

from bumble.hci import HCI_Reset_Command
from coexist import STACK_GUARD_ASSERTION
from dashboard import Guest, GuestFaultError, H4Controller, Qmp, psram_arguments, resume_guest, retain_failure
# Keep the existing CI entry point; these also run without BLE dependencies.
from test_fusion_playback import FusionPlaybackTests
from test_stack_headroom import StackHeadroomTests


class MemoryConfigTests(unittest.TestCase):
    def test_qemu_memory_matches_the_effective_firmware_config(self):
        with tempfile.TemporaryDirectory() as directory:
            image = Path(directory) / 'nuttx.merged.bin'
            config = image.with_name('.config')
            self.assertEqual(psram_arguments(image), [])
            config.write_text('# CONFIG_ESP32S3_SPIRAM is not set\n')
            self.assertEqual(psram_arguments(image), [])
            config.write_text('CONFIG_ESP32S3_SPIRAM=y\nCONFIG_ESP32S3_SPIRAM_SIZE=8388608\n')
            self.assertEqual(psram_arguments(image), ['-m', '8M'])
            config.write_text('CONFIG_ESP32S3_SPIRAM=y\n')
            with self.assertRaisesRegex(ValueError, 'PSRAM size'):
                psram_arguments(image)


class StackGuardTests(unittest.TestCase):
    def test_guard_assertion_identifies_the_console_on_one_or_two_cores(self):
        for task in (b'task', b'task(CPU0)', b'task(CPU1)'):
            with self.subTest(task=task):
                prefix = b'Assertion failed stack margin overwritten: at file: :0 ' + task + b': '
                self.assertIsNotNone(STACK_GUARD_ASSERTION.search(prefix + b'tracker_sim_init'))
                self.assertIsNone(STACK_GUARD_ASSERTION.search(prefix + b'motion_tracker'))


class StartupDiagnosticsTests(unittest.IsolatedAsyncioTestCase):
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
