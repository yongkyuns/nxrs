"""Protect serial-use diagnostic command registration regeneration."""
import io
import json
from pathlib import Path
import unittest
import tempfile
from unittest.mock import patch

from relink_rust import (digest, freeze_native_context, freeze_partial, fresh_link_arguments,
                        lock_build_tree, optimization_override, refresh_registration,
                        selected_helpers, validate_bundle_math, validate_platform_link)


class NativeMathTests(unittest.TestCase):
    def setUp(self):
        self.temporary = tempfile.TemporaryDirectory()
        self.addCleanup(self.temporary.cleanup)
        self.root = Path(self.temporary.name)
        self.bundle = self.root / 'bundle'
        self.bundle.mkdir()
        app, include = self.root / 'app', self.root / 'nuttx/include'
        app.mkdir()
        (include / 'nuttx').mkdir(parents=True)
        self.config = include.parent / '.config'
        self.config.write_text('CONFIG_LIBM_TOOLCHAIN=y\n')
        self.header = include / 'nuttx/config.h'
        self.header.write_text('#define CONFIG_LIBM_TOOLCHAIN 1\n')
        self.context = self.bundle / 'native-context.json'
        self.context.write_text(json.dumps(dict(schema=1, target='xtensa-esp32s3-nuttx',
            directory=str(app), include=str(include), cc=['/sdk/bin/gcc'], ar=['/sdk/bin/ar'],
            cflags=['-O2', '-mabi=windowed'], config_sha256=digest(self.header),
            effective_config_sha256=digest(self.config), headers_sha256='c' * 64)))
        (self.bundle / 'rust-input.elf').write_bytes(b'qualified input')
        (self.bundle / 'rust-partial.map').write_text('selected native members')
        providers = {}
        for name in ('runtime', 'libm'):
            archive = self.root / (name + '.a')
            archive.write_bytes(name.encode())
            providers[name] = dict(path=str(archive), sha256=digest(archive))
        self.report = self.bundle / 'rust-link.json'
        self.report.write_text(json.dumps(dict(
            platform_math=dict(native_context_sha256=digest(self.context), **providers),
            output_sha256=digest(self.bundle / 'rust-input.elf'),
            partial_map_sha256=digest(self.bundle / 'rust-partial.map'))))
        self.proof = dict(native_context_sha256=digest(self.context), rust_link_sha256=digest(self.report))

    def test_exact_context_and_current_libraries_are_accepted(self):
        out = self.root / 'saved'
        out.mkdir()
        saved = freeze_native_context(self.context, out)
        self.assertEqual(saved.read_bytes(), self.context.read_bytes())
        self.assertEqual(validate_platform_link(self.bundle, saved), self.proof)
        validate_bundle_math(self.bundle, self.proof, saved)

    def test_cached_input_without_fresh_link_report_is_rejected(self):
        self.report.unlink()
        with self.assertRaisesRegex(ValueError, 'fresh platform math link report'):
            validate_platform_link(self.bundle, self.context)

    def test_changed_provider_input_or_map_is_rejected(self):
        cases = [(self.root / 'libm.a', 'selected platform libm'),
                 (self.root / 'runtime.a', 'selected platform runtime'),
                 (self.bundle / 'rust-input.elf', 'link output'),
                 (self.bundle / 'rust-partial.map', 'partial map')]
        for path, message in cases:
            original = path.read_bytes()
            path.write_bytes(original + b' changed')
            with self.subTest(path=path), self.assertRaisesRegex(ValueError, message):
                validate_bundle_math(self.bundle, self.proof, self.context)
            path.write_bytes(original)

    def test_different_final_tree_flags_are_rejected(self):
        final = self.root / 'final-context.json'
        context = json.loads(self.context.read_text())
        context['cflags'].append('-mabi=call0')
        final.write_text(json.dumps(context))
        with self.assertRaisesRegex(ValueError, 'recapture and rebuild on this prepared tree'):
            validate_bundle_math(self.bundle, self.proof, final)

    def test_modified_report_is_rejected_even_with_matching_inputs(self):
        self.report.write_text(self.report.read_text() + '\n')
        with self.assertRaisesRegex(ValueError, 'link report changed'):
            validate_bundle_math(self.bundle, self.proof, self.context)

    def test_incomplete_or_inaccessible_context_is_rejected(self):
        out = self.root / 'out'
        out.mkdir()
        original = json.loads(self.context.read_text())
        for field, value, message in [('cflags', [], 'measured cflags'),
                                      ('headers_sha256', '', 'measured headers_sha256'),
                                      ('directory', '/unavailable/foreign/tree', 'same accessible prepared tree')]:
            self.context.write_text(json.dumps(dict(original, **{field: value})))
            with self.subTest(field=field), self.assertRaisesRegex(ValueError, message):
                freeze_native_context(self.context, out)

    def test_stale_or_software_native_config_cannot_claim_c_rust_toolchain_parity(self):
        out = self.root / 'out'
        out.mkdir()
        self.config.write_text('CONFIG_LIBM=y\n')
        with self.assertRaisesRegex(ValueError, 'configuration changed'):
            freeze_native_context(self.context, out)
        context = json.loads(self.context.read_text())
        context['effective_config_sha256'] = digest(self.config)
        self.header.write_text('#define CONFIG_LIBM 1\n')
        context['config_sha256'] = digest(self.header)
        self.context.write_text(json.dumps(context))
        with self.assertRaisesRegex(ValueError, 'CONFIG_LIBM_TOOLCHAIN=y for both C and Rust'):
            freeze_native_context(self.context, out)

    def test_fresh_application_link_changes_with_context_and_output(self):
        original = fresh_link_arguments(self.context, self.bundle)
        self.assertNotEqual(original, fresh_link_arguments(self.context, self.root / 'next'))
        self.context.write_text(self.context.read_text() + '\n')
        self.assertNotEqual(original, fresh_link_arguments(self.context, self.bundle))


class RegistrationTests(unittest.TestCase):
    def test_stale_paired_helpers_are_not_selected_for_individual_image(self):
        with tempfile.TemporaryDirectory() as directory:
            app = Path(directory)
            for name in ('esp32s3_cycles.c', 'nxrs_target_helper.c',
                         *[f'nxrs_target_helper_{i}.c' for i in range(1, 7)]):
                (app / name).touch()
            self.assertEqual(selected_helpers(app, ['nxrs_target_helper.c', 'nxrs_target_helper_1.c']),
                             ['esp32s3_cycles.c', 'nxrs_target_helper.c',
                              'nxrs_target_helper_1.c'])
            with self.assertRaises(ValueError):
                selected_helpers(app, ['missing-current-helper.c'])

    def test_build_tree_lock_rejects_parallel_mutation_and_releases(self):
        with tempfile.TemporaryDirectory() as directory:
            tree = Path(directory)
            with lock_build_tree(tree):
                with self.assertRaisesRegex(RuntimeError, 'already in use'):
                    lock_build_tree(tree)
            with lock_build_tree(tree):
                pass
    def test_numeric_optimization_is_not_a_toml_string(self):
        self.assertTrue(optimization_override('2').endswith('opt-level=2'))
        self.assertTrue(optimization_override('z').endswith('opt-level="z"'))
        self.assertIn('nxrs-footprint-demo', optimization_override('2'))

    def test_fresh_partial_is_not_replaced_by_cache(self):
        with patch.object(Path, 'is_file', return_value=True), \
                patch('relink_rust.shutil.copy2') as copy:
            self.assertFalse(freeze_partial([], 'cq-scale', Path('/fresh/input.elf')))
            copy.assert_not_called()

    def test_freezes_only_identified_relocatable_xtensa_cache(self):
        messages = [dict(reason='compiler-artifact', target=dict(name='cq-scale'),
                         executable='/cargo/release/cq-scale')]
        with patch.object(Path, 'is_file', return_value=False), \
                patch('relink_rust.subprocess.check_output',
                      return_value='Type: REL (Relocatable file)\nMachine: Xtensa\n'), \
                patch('relink_rust.shutil.copy2') as copy:
            self.assertTrue(freeze_partial(messages, 'cq-scale', Path('/frozen/input.elf')))
            copy.assert_called_once_with(Path('/cargo/release/cq-scale'), Path('/frozen/input.elf'))

    def test_rejects_missing_duplicate_host_or_final_executables(self):
        message = dict(reason='compiler-artifact', target=dict(name='cq-scale'),
                       executable='/cargo/release/cq-scale')
        with patch.object(Path, 'is_file', return_value=False):
            for messages in ([], [message, message]):
                with self.subTest(messages=messages), self.assertRaises(ValueError):
                    freeze_partial(messages, 'cq-scale', Path('/frozen/input.elf'))
            for header in ('Type: EXEC\nMachine: Xtensa', 'Type: REL\nMachine: X86-64'):
                with self.subTest(header=header), \
                        patch('relink_rust.subprocess.check_output', return_value=header), \
                        self.assertRaises(ValueError):
                    freeze_partial([message], 'cq-scale', Path('/frozen/input.elf'))

    def test_removes_stale_registry_and_rebuilds_all_app_stamps(self):
        tree = Path('/prepared/tree')
        variables = ['NXRS_APP_COMMAND=cq_reuse', 'NXRS_STD_ELF=/saved/input.elf']
        env, log = {'PATH': '/tool/bin'}, io.StringIO()
        with patch('relink_rust.subprocess.run') as run:
            refresh_registration(tree, variables, env, log)
        commands = [call.args[0] for call in run.call_args_list]
        self.assertEqual([command[-1] for command in commands],
                         ['clean_context', 'clean', 'context'])
        self.assertEqual([command[command.index('-C') + 1] for command in commands],
                         ['/prepared/tree/apps/builtin', '/prepared/tree/apps',
                          '/prepared/tree/apps'])
        for call in run.call_args_list:
            self.assertIn('TOPDIR=/prepared/tree/nuttx', call.args[0])
            self.assertIn('APPDIR=/prepared/tree/apps', call.args[0])
            for variable in variables:
                self.assertIn(variable, call.args[0])
            self.assertTrue(call.kwargs['check'])
            self.assertIs(call.kwargs['env'], env)
            self.assertIs(call.kwargs['stdout'], log)


if __name__ == '__main__':
    unittest.main()
