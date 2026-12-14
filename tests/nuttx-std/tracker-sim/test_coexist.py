import asyncio
import contextlib
from dataclasses import replace
import hashlib
import io
import json
from pathlib import Path
import tempfile
from types import SimpleNamespace
import tomllib
import unittest
from unittest.mock import AsyncMock, call, patch

from bumble.hci import HCI_Reset_Command
from coexist import (
    EXPORT_HEAP_FLOOR, STACK_GUARD_ASSERTION, STACK_TASKS,
    check_heap_samples, check_stack_headroom, main, retain_memory,
)
from dashboard import Guest, GuestFaultError, H4Controller, Qmp, resume_guest, retain_failure
from test_nuttx_memory import HeapRow


def snapshot(used, tracker_size=1000):
    names = [name for name, count in STACK_TASKS.items() for _ in range(count)]
    rows = [f'{pid} {tracker_size if name == "motion_tracker" else 1000} '
            f'{used if name == "motion_tracker" else 700} {name}'
            for pid, name in enumerate(names, 1)]
    return ('\n'.join(['PID   SIZE   USED   THREAD NAME', *rows]) + '\n').encode()


def heap_samples():
    baseline = HeapRow(131072, 16384, 114688, 32768, 65536, 16, 2)
    warm = replace(baseline, used=16640, free=114432, maxused=40000, maxfree=65280)
    return {'Umem': baseline}, [
        {'Umem': warm},
        *[{'Umem': replace(warm, maxused=40000 + cycle)} for cycle in range(1, 4)],
    ]


class StackHeadroomTests(unittest.TestCase):
    def test_guard_assertion_identifies_the_console_on_one_or_two_cores(self):
        for task in (b'task', b'task(CPU0)', b'task(CPU1)'):
            with self.subTest(task=task):
                prefix = b'Assertion failed stack margin overwritten: at file: :0 ' + task + b': '
                self.assertIsNotNone(STACK_GUARD_ASSERTION.search(prefix + b'tracker_sim_init'))
                self.assertIsNone(STACK_GUARD_ASSERTION.search(prefix + b'motion_tracker'))

    def test_entry_reservation_covers_retained_peak_and_native_overhead(self):
        # Run 45913615465 at 66c57797: 46 samples retained this peak in
        # coexist.log. The native task report exposed 520 fewer usable bytes
        # than the requested 14,848 B reservation.
        observed_request, observed_size, observed_used = 14848, 14328, 12352
        with self.assertRaisesRegex(AssertionError, '1976/14328 B free'):
            check_stack_headroom(snapshot(observed_used, observed_size))

        manifest = Path(__file__).resolve().parents[3] / 'app/motion-tracker/Cargo.toml'
        request = tomllib.loads(manifest.read_text())['package']['metadata']['nxrs']['firmware']['stack-size']
        projected_size = request - (observed_request - observed_size)
        with contextlib.redirect_stdout(io.StringIO()) as output:
            check_stack_headroom(snapshot(observed_used, projected_size))
        # Cover the existing 20% target, not only the 15% rejection floor.
        # This is a budget regression; rerunning export and maps on the target
        # must still measure their actual usable capacities and touched peaks.
        self.assertIn('PASS: motion_tracker', output.getvalue())

    def test_headroom_boundaries_use_the_highest_recorded_usage(self):
        for used, status in [(800, 'PASS'), (801, 'WARN'), (850, 'WARN')]:
            with self.subTest(used=used), contextlib.redirect_stdout(io.StringIO()) as output:
                check_stack_headroom(snapshot(used) + snapshot(700))
                self.assertIn(f'{status}: motion_tracker', output.getvalue())

        with self.assertRaisesRegex(AssertionError, 'below the 15% stack headroom floor'):
            check_stack_headroom(snapshot(851) + snapshot(700))

    def test_missing_imu_cannot_pass(self):
        incomplete = snapshot(800).replace(b' imu-acquire\n', b' absent\n', 1)
        with self.assertRaisesRegex(AssertionError, 'never observed all tracker tasks'):
            check_stack_headroom(incomplete)


class MemoryReportTests(unittest.TestCase):
    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.build = Path(folder.name)
        nuttx = self.build / 'nuttx'
        nuttx.mkdir()
        for name, content in [('nuttx.merged.bin', b'merged firmware'), ('nuttx', b'ELF'),
                              ('nuttx.bin', b'packaged firmware')]:
            (nuttx / name).write_bytes(content)
        (self.build / 'resolved-profile.json').write_text('{"profile":"fixture"}\n')
        self.args = SimpleNamespace(
            image=nuttx / 'nuttx.merged.bin', log=self.build / 'coexist.log',
            export=True, tiles=False, wall_clock=True, shift=None,
            export_seconds=60, tile_write_loss=False,
        )
        self.args.log.write_bytes(b'console from this run\n')
        self.destination = self.args.log.with_suffix('.memory.json')

    def measurements(self, memory):
        memory['stack'] = check_stack_headroom(snapshot(850) + snapshot(700))
        if self.args.export:
            memory['heap'] = check_heap_samples(*heap_samples())

    def write_footprint(self):
        artifacts = {}
        for name in ('nuttx/nuttx', 'nuttx/nuttx.bin', 'resolved-profile.json'):
            content = (self.build / name).read_bytes()
            artifacts[name] = {'bytes': len(content), 'sha256': hashlib.sha256(content).hexdigest()}
        path = self.build / 'footprint.json'
        path.write_text(json.dumps({'schema': 'nxrs-firmware-footprint-v1', 'artifacts': artifacts}))
        return path

    def write_binary_hashes(self):
        path = self.build / 'binaries.sha256'
        path.write_text(''.join(
            f'{hashlib.sha256((self.build / name).read_bytes()).hexdigest()}  /old/build/{name}\n'
            for name in ('nuttx/nuttx', 'nuttx/nuttx.merged.bin')
        ))
        return path

    def test_export_retains_peaks_each_imu_and_heap_checkpoints(self):
        with contextlib.redirect_stdout(io.StringIO()), retain_memory(self.args) as memory:
            self.measurements(memory)
        report = json.loads(self.destination.read_text())
        self.assertTrue(report['passed'])
        self.assertEqual(report['scenario'], 'export')
        self.assertEqual(report['stack']['complete_samples'], 2)
        tracker, = [row for row in report['stack']['tasks'] if row['name'] == 'motion_tracker']
        self.assertEqual(tracker, {
            'pid': 1, 'name': 'motion_tracker', 'capacity_bytes': 1000,
            'peak_used_bytes': 850, 'free_bytes': 150, 'samples': 2, 'below_target': True,
        })
        imus = [row for row in report['stack']['tasks'] if row['name'] == 'imu-acquire']
        self.assertEqual({row['pid'] for row in imus}, {3, 4})
        heap = report['heap']
        self.assertEqual(heap['baseline']['Umem']['used'], 16384)
        self.assertEqual(heap['warmup']['Umem']['used'], 16640)
        self.assertEqual([cycle['Umem']['maxused'] for cycle in heap['checked_cycles']],
                         [40001, 40002, 40003])
        result, = heap['results']
        self.assertEqual(result['cycles'], 3)
        self.assertEqual(result['first_use_used_delta'], 256)
        self.assertEqual(result['first_use_maxfree_delta'], -256)
        self.assertTrue(result['stable_after_warmup'])
        self.assertEqual(heap['largest_free_block_floor_bytes'], EXPORT_HEAP_FLOOR)
        self.assertEqual(report['artifacts']['nuttx/nuttx.merged.bin']['sha256'],
                         hashlib.sha256(b'merged firmware').hexdigest())
        self.assertEqual(report['console']['sha256'], hashlib.sha256(b'console from this run\n').hexdigest())
        self.assertIn('footprint.json', report['missing_inputs'])
        self.assertIn('nuttx/.config', report['missing_inputs'])

    def test_tiles_retains_only_its_stack_measurements(self):
        self.args.export, self.args.tiles, self.args.tile_write_loss = False, True, True
        with contextlib.redirect_stdout(io.StringIO()), retain_memory(self.args) as memory:
            self.measurements(memory)
        report = json.loads(self.destination.read_text())
        self.assertEqual(report['scenario'], 'tiles')
        self.assertEqual(report['options'], {'tile_write_loss': True})
        self.assertIsNone(report['heap'])
        self.assertIn('heap recovery in the map scenario', report['not_measured'])

    def test_failure_after_memory_checks_removes_old_success_and_keeps_new_diagnostics(self):
        self.destination.write_text('{"passed":true}\n')
        failure = self.args.log.with_suffix('.failure.json')
        failure.write_text('old diagnostics')
        error = RuntimeError('original scenario failure')
        with self.assertRaisesRegex(RuntimeError, 'original scenario failure') as caught:
            with contextlib.redirect_stdout(io.StringIO()), retain_memory(self.args) as memory:
                self.assertFalse(self.destination.exists())
                self.assertFalse(failure.exists())
                self.measurements(memory)
                failure.write_text('current diagnostics')
                raise error
        self.assertIs(caught.exception, error)
        self.assertFalse(self.destination.exists())
        self.assertEqual(failure.read_text(), 'current diagnostics')

    def test_incomplete_memory_checks_cannot_produce_a_success_report(self):
        with self.assertRaisesRegex(AssertionError, 'did not finish its memory checks'):
            with contextlib.redirect_stdout(io.StringIO()), retain_memory(self.args) as memory:
                memory['stack'] = check_stack_headroom(snapshot(800))
        self.assertFalse(self.destination.exists())

    def test_image_or_build_change_during_the_run_rejects_the_report(self):
        for path in (self.args.image, self.build / 'resolved-profile.json'):
            with self.subTest(path=path.name):
                with self.assertRaisesRegex(AssertionError, 'changed during the scenario'):
                    with contextlib.redirect_stdout(io.StringIO()), retain_memory(self.args) as memory:
                        self.measurements(memory)
                        path.write_bytes(path.read_bytes() + b'changed')
                self.assertFalse(self.destination.exists())

    def test_matching_footprint_is_identified_and_stale_footprint_is_rejected(self):
        footprint = self.write_footprint()
        with contextlib.redirect_stdout(io.StringIO()), retain_memory(self.args) as memory:
            self.measurements(memory)
        report = json.loads(self.destination.read_text())
        self.assertEqual(report['artifacts']['footprint.json']['sha256'],
                         hashlib.sha256(footprint.read_bytes()).hexdigest())
        self.assertNotIn('footprint.json', report['missing_inputs'])
        (self.build / 'nuttx/nuttx').write_bytes(b'rebuilt ELF')
        with self.assertRaisesRegex(AssertionError, 'footprint report does not match nuttx/nuttx'):
            with retain_memory(self.args):
                self.fail('a stale footprint must be rejected before starting QEMU')
        self.assertFalse(self.destination.exists())

    def test_relocated_binary_hashes_match_but_a_swapped_image_cannot_pass(self):
        self.write_binary_hashes()
        self.write_footprint()
        with contextlib.redirect_stdout(io.StringIO()), retain_memory(self.args) as memory:
            self.measurements(memory)
        report = json.loads(self.destination.read_text())
        self.assertNotIn('binaries.sha256', report['missing_inputs'])
        self.args.image.write_bytes(b'different merged firmware with the old ELF')
        with self.assertRaisesRegex(AssertionError, 'binary hash record does not match nuttx/nuttx.merged.bin'):
            with retain_memory(self.args):
                self.fail('the executed image must match the build hash record')
        self.assertFalse(self.destination.exists())

    def test_binary_hashes_reject_ambiguous_suffixes_and_basename_only_matches(self):
        for replacement in ('duplicate', 'basename only'):
            with self.subTest(replacement=replacement):
                path = self.write_binary_hashes()
                if replacement == 'duplicate':
                    path.write_text(path.read_text() + path.read_text().replace('/old/build/', '/other/build/'))
                else:
                    path.write_text(path.read_text().replace('/old/build/nuttx/', '/other/'))
                with self.assertRaisesRegex(AssertionError, 'binary hash record must identify'):
                    with retain_memory(self.args):
                        self.fail('the full artifact path suffix must identify one build entry')
                self.assertFalse(self.destination.exists())

    def test_rejected_scenario_arguments_remove_old_reports_before_setup(self):
        for options in (['--tile-write-loss'], ['--export', '--export-seconds', '59']):
            with self.subTest(options=options):
                self.destination.write_text('{"passed":true}\n')
                failure = self.args.log.with_suffix('.failure.json')
                failure.write_text('old diagnostics')
                command = ['coexist.py', str(self.args.image), '--log', str(self.args.log), *options]
                with patch('sys.argv', command), contextlib.redirect_stderr(io.StringIO()):
                    with self.assertRaises(SystemExit) as caught:
                        main()
                self.assertEqual(caught.exception.code, 2)
                self.assertFalse(self.destination.exists())
                self.assertFalse(failure.exists())

    def test_unmeasured_scenario_removes_previous_report_without_inventing_results(self):
        self.destination.write_text('{"passed":true}\n')
        self.args.export = False
        with retain_memory(self.args):
            pass
        self.assertFalse(self.destination.exists())

    def test_failed_report_write_cannot_leave_a_success_report(self):
        self.destination.write_text('{"passed":true}\n')
        with self.assertRaisesRegex(OSError, 'storage unavailable'):
            with patch.object(Path, 'replace', side_effect=OSError('storage unavailable')):
                with contextlib.redirect_stdout(io.StringIO()), retain_memory(self.args) as memory:
                    self.measurements(memory)
        self.assertFalse(self.destination.exists())
        self.assertFalse(self.destination.with_suffix('.json.tmp').exists())

    def test_heap_samples_still_enforce_the_largest_free_block_floor(self):
        baseline, samples = heap_samples()
        samples = [{'Umem': replace(row['Umem'], maxfree=EXPORT_HEAP_FLOOR - 1)} for row in samples]
        with self.assertRaisesRegex(AssertionError, 'largest free block cannot accommodate'):
            check_heap_samples(baseline, samples)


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
