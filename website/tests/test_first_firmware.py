"""Source-workflow and console rejection tests; no firmware or emulator required."""
from __future__ import annotations

import os
from pathlib import Path
import shlex
import subprocess
import sys
import tempfile
import tomllib
import unittest
from unittest.mock import patch

from check_examples import ROOT, blinky_sources, block, command, create_project, phases

# The target console runner uses Unix PTYs; source checks remain portable.
if os.name == 'posix':
    from first_firmware import Console, validate_response


class SourceWorkflowTests(unittest.TestCase):
    def test_create_command_is_cargo_new_not_binary_copy(self):
        with tempfile.TemporaryDirectory() as directory:
            project = Path(directory).resolve() / 'hello'
            args = command('getting-started.md', 'create', project)
            self.assertEqual(args, ['cargo', 'new', str(project)])
            with patch('check_examples.run') as invoke:
                project.mkdir()
                with self.assertRaises(FileExistsError):
                    create_project(project, {})
                invoke.assert_not_called()

    def test_manifest_and_hello_are_the_published_source(self):
        reference = ROOT / 'website/examples/basic-firmware'
        manifest = tomllib.loads((reference / 'Cargo.toml').read_text())
        self.assertEqual(manifest['package']['name'], 'hello')
        self.assertNotIn('metadata', manifest['package'])
        self.assertNotIn('bin', manifest)
        self.assertEqual(block('getting-started.md', 'source', 'rust').strip(),
                         (reference / 'src/main.rs').read_text().strip())
        self.assertFalse(manifest.get('dependencies'))

    def test_full_worker_matches_tested_source(self):
        reference = (ROOT / 'website/examples/basic-firmware/examples/worker.rs').read_text()
        self.assertEqual(block('worker.md', 'worker-source', 'rust').strip(),
                         reference.split('#[cfg(test)]')[0].strip())
        cases = phases()
        self.assertEqual([name for name, _, _ in cases], ['hello', 'edited', 'worker'])
        self.assertEqual(len({source for _, source, _ in cases}), 3)
        self.assertEqual(len({expected for _, _, expected in cases}), 3)

    def test_blinky_tutorial_source_and_commands(self):
        manifest, source = blinky_sources()
        self.assertNotIn('metadata', tomllib.loads(manifest)['package'])
        self.assertIn('thread::sleep(HALF_PERIOD)', source)
        self.assertIn('timer::periodic(HEARTBEAT, move ||', source)
        self.assertIn('inbox.wait(None)', source)
        self.assertIn('events.downgrade()', source)
        self.assertIn('timer_events.try_send(Event::Timer)', source)
        self.assertNotIn('Instant::now()', source)
        project = Path(tempfile.gettempdir()).resolve() / 'blinky'
        self.assertEqual(block('blinky.md', 'blinky-create', 'sh').strip(), 'cargo new app/blinky')
        self.assertEqual(tomllib.loads(manifest)['dependencies']['led'],
                         {'path': '../../hal/led'})
        self.assertEqual(command('blinky.md', 'blinky-create', project), ['cargo', 'new', str(project)])
        self.assertEqual(command('blinky.md', 'blinky-add-led', project), ['cargo', 'add', 'led'])
        self.assertEqual(command('blinky.md', 'blinky-add', project), ['cargo', 'add', 'messaging', 'logging', 'log@0.4', 'timer'])
        self.assertEqual(block('blinky.md', 'blinky-minimal-output', 'text').splitlines(),
                         ['LED on', 'LED off'])
        self.assertEqual(command('blinky.md', 'blinky-host', project), ['NXRS_PLATFORM=mock', 'cargo', 'run'])
        self.assertEqual(command('blinky.md', 'blinky-build', project),
                         ['cargo', 'nxrs', 'build', '--target', 'wroom_blinky'])
        profile = tomllib.loads((ROOT / 'platform/nuttx/esp32s3/wroom/profiles/wroom-blinky.toml').read_text())
        excerpt = tomllib.loads(block('blinky.md', 'blinky-profile', 'toml'))
        self.assertEqual(excerpt['hal'], profile['hal'])
        for key, value in excerpt['kconfig']['values'].items():
            self.assertEqual(value, profile['kconfig']['values'][key])
        self.assertEqual(command('blinky.md', 'blinky-board', project),
                         ['cargo', 'nxrs', 'build', '--target', 'pico2w_blinky'])
        self.assertEqual(command('blinky.md', 'blinky-cores3', project),
                         ['cargo', 'nxrs', 'build', '--target', 'm5stack_cores3_blinky'])
        output = block('blinky.md', 'blinky-output', 'text')
        self.assertEqual([line for line in output.splitlines() if 'LED ' in line],
                         ['[INFO blinky] LED on', '[INFO blinky] LED off'] * 3)
        self.assertGreaterEqual(output.count('[INFO blinky] Timer'), 2)
        launch = block('blinky.md', 'blinky-qemu', 'sh')
        self.assertIn('source ../../target/qemu-tools/environment.sh', launch)
        self.assertIn('../../target/build/blinky-wroom_blinky/nuttx/nuttx.merged.bin', launch)
        subprocess.run(['bash', '-n'], input=launch, text=True, check=True)

    def test_target_command_builds_external_source_without_dry_run(self):
        project = Path(tempfile.gettempdir()).resolve() / 'hello'
        args = command('firmware.md', 'build', project)
        self.assertEqual(args, ['cargo', 'nxrs', 'build', '--target', 'esp32s3_qemu_mock'])
        self.assertNotIn('--dry-run', args)
        self.assertEqual(command('getting-started.md', 'host', project),
                         ['cargo', 'run'])

    def test_setup_and_launch_are_explicit(self):
        self.assertEqual(shlex.split(block('getting-started.md', 'install', 'sh')),
                         ['cargo', 'install', '--path', 'tools/build', '--locked'])
        packages = block('firmware.md', 'packages', 'sh').splitlines()
        self.assertEqual(shlex.split(packages[1])[:4], ['sudo', 'apt-get', 'install', '-y'])
        launch = block('firmware.md', 'qemu', 'sh')
        self.assertTrue(launch.startswith('(\n'))
        for item in ('-machine esp32s3', '-nic none', '-snapshot', 'target/build/hello-esp32s3_qemu_mock/', 'if=mtd,format=raw'):
            self.assertIn(item, launch)
        subprocess.run(['bash', '-n'], input=launch, text=True, check=True)


@unittest.skipUnless(os.name == 'posix', 'target console requires Unix PTYs')
class ConsoleTests(unittest.TestCase):
    def test_timer_smp_requires_distinct_cores_and_callbacks(self):
        expected = 'TIMER_SMP PASS rounds=16 owner=0 callback=1 notifications=20000'
        validate_response(f'timer_smp\n{expected} callbacks=16 mismatches=0 wrong_cpu=0\nnsh>', 'timer_smp', expected)
        for line in (expected + ' callbacks=2 mismatches=0 wrong_cpu=0',
                     expected + ' callbacks=16 mismatches=1 wrong_cpu=0',
                     expected.replace('callback=1', 'callback=0') + ' callbacks=16 mismatches=0 wrong_cpu=0'):
            with self.assertRaises(ValueError):
                validate_response(f'timer_smp\n{line}\nnsh>', 'timer_smp', expected)

    def test_exact_output_and_shell_status(self):
        validate_response(' hello\r\nHello from NXRS\r\nnsh>', 'hello', 'Hello from NXRS')
        validate_response(' echo $?\r\n0\r\nnsh>', 'echo $?', '0')
        validate_response('Hello from NXRS\nnsh>', 'hello', 'Hello from NXRS')
        blinky = block('blinky.md', 'blinky-output', 'text').strip()
        validate_response(f'blinky\n{blinky}\nnsh>', 'blinky', blinky)
        without_timer = blinky.replace('\n[INFO blinky] Timer', '')
        with self.assertRaises(ValueError):
            validate_response(f'blinky\n{without_timer}\nnsh>', 'blinky', blinky)
        with self.assertRaises(ValueError):
            validate_response(f'blinky\n{without_timer}\n[INFO blinky] Timer\n[INFO blinky] Timer\nnsh>',
                              'blinky', blinky)
        with self.assertRaises(ValueError):
            validate_response(f'blinky\n{blinky.replace("LED on", "LED off", 1)}\nnsh>', 'blinky', blinky)

    def test_echo_partial_duplicate_wrong_revision_and_nonzero_fail(self):
        for text in ('hello\nnsh>', 'hello\nHello from NXRS',
                     'hello\nHello from NXRS\nHello from NXRS\nnsh>',
                     'hello\nHello again from NXRS\nnsh>',
                     'hello\nHello from NXRS\npanic\nnsh>'):
            with self.subTest(text=text), self.assertRaises(ValueError):
                validate_response(text, 'hello', 'Hello from NXRS')
        for text in ('echo $?\nnsh>', 'echo $?\n1\nnsh>', 'echo $?\n0\n0\nnsh>'):
            with self.subTest(text=text), self.assertRaises(ValueError):
                validate_response(text, 'echo $?', '0')

    def test_readline_clear_to_eol_prefix_is_command_echo(self):
        # NSH's exact response shape from tutorial run 42939498260.
        for expected in ('Hello from NXRS', 'Hello again from NXRS', 'Processed total: 6'):
            with self.subTest(expected=expected):
                validate_response(f' \x1b[Khello\r\r\n{expected}\r\r\nnsh>', 'hello', expected)
        validate_response(' \x1b[Kecho $?\r\r\n0\r\r\nnsh>', 'echo $?', '0')

    def test_readline_echo_does_not_relax_output_checks(self):
        for text in ('\x1b[Khello\nnsh>',
                     '\x1b[Khello\nHello from NXRS',
                     '\x1b[Khello\nHello from NXRS\nHello from NXRS\nnsh>',
                     '\x1b[Khello\nHello again from NXRS\nnsh>',
                     '\x1b[Khello\nHello from NXRS\npanic\nnsh>',
                     '\x1b[Khello\n\x1b[KHello from NXRS\nnsh>',
                     '\x1b[Khello\nHello\x1b[K from NXRS\nnsh>',
                     '\x1b[Khello\n\x1b[K\nHello from NXRS\nnsh>',
                     '\x1b[2Khello\nHello from NXRS\nnsh>',
                     '\x1b[K\x1b[Khello\nHello from NXRS\nnsh>',
                     '\x1b[Khello\nhello\nHello from NXRS\nnsh>'):
            with self.subTest(text=text), self.assertRaises(ValueError):
                validate_response(text, 'hello', 'Hello from NXRS')
        for text in ('\x1b[Kecho $?\nnsh>', '\x1b[Kecho $?\n1\nnsh>',
                     '\x1b[Kecho $?\n0\n0\nnsh>', '\x1b[Kecho $?\n\x1b[K0\nnsh>'):
            with self.subTest(text=text), self.assertRaises(ValueError):
                validate_response(text, 'echo $?', '0')

    def test_fragmented_readline_echo_keeps_raw_transcript(self):
        chunks = [b' ', b'\x1b', b'[', b'Khello', b'\r\r\n',
                  b'Hello from NXRS', b'\r\r\n', b'ns', b'h>']
        with tempfile.TemporaryDirectory() as directory:
            log = Path(directory) / 'readline.log'
            console = Console([sys.executable, '-u', '-c',
                               'import time; time.sleep(60)'], log)
            try:
                with patch('first_firmware.select.select', return_value=([console.fd], [], [])), \
                     patch('first_firmware.os.read', side_effect=chunks) as read:
                    response = console.until('nsh>', 5)
                    self.assertEqual(read.call_count, len(chunks))
                validate_response(response, 'hello', 'Hello from NXRS')
            finally:
                console.close()
            self.assertEqual(log.read_bytes(), b''.join(chunks))
            self.assertIsNotNone(console.process.poll())

    def test_timeout_closes_owned_child_and_keeps_transcript(self):
        with tempfile.TemporaryDirectory() as directory:
            log = Path(directory) / 'timeout.log'
            console = Console([sys.executable, '-u', '-c',
                               'import time; print("started", flush=True); time.sleep(60)'], log)
            try:
                console.until('started', 5)
                with self.assertRaises(TimeoutError):
                    console.until('nsh>', 0.05)
            finally:
                console.close()
            self.assertIsNotNone(console.process.poll())
            self.assertIn(b'started', log.read_bytes())
            console.close()  # Idempotent cleanup.

    def test_output_limit_is_enforced(self):
        with tempfile.TemporaryDirectory() as directory:
            log = Path(directory) / 'overflow.log'
            console = Console([sys.executable, '-u', '-c', 'print("x" * 4096)'], log, limit=256)
            try:
                with self.assertRaisesRegex(RuntimeError, 'transcript limit'):
                    console.until('nsh>', 5)
            finally:
                console.close()
            self.assertLessEqual(log.stat().st_size, 256)
            self.assertIsNotNone(console.process.poll())


if __name__ == '__main__':
    unittest.main()
