"""Repository-wide HAL organization and native-boundary regression controls."""
import hashlib
import importlib.util
from pathlib import Path
import re
import tempfile
import tomllib
import unittest

ROOT = Path(__file__).resolve().parents[2]
SPEC = importlib.util.spec_from_file_location('architecture', ROOT / 'tools/check-architecture.py')
CHECK = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(CHECK)


class HalBoundariesTests(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self.tmp.cleanup)
        self.root = Path(self.tmp.name)

    def write(self, name, value):
        path = self.root / name
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(value)
        return path

    def errors(self):
        return CHECK.inspect_hal_boundaries(self.root)

    def test_shared_behavior_rejects_attribute_expression_and_environment_selection(self):
        for module in ('api.rs', 'worker.rs', 'controller.rs', 'replay/mod.rs', 'model/pico.rs', 'shared/station.rs',
                       'gatt/client.rs', 'gatt_driver.rs', 'gatt_backend.rs'):
            for selection in ('#[cfg(target_os = "linux")] fn f() {}',
                              '#[cfg(unix)] fn f() {}',
                              'let x = cfg!(nxrs_hal_platform = "nuttx");',
                              '#[cfg(hal_enabled)] fn f() {}',
                              '#[cfg(hal_mock)] fn f() {}',
                              '#[cfg(platform = "simulation")] fn f() {}',
                              '#[cfg_attr(platform = "mock", allow(dead_code))] fn f() {}',
                              'let x = cfg!(platform = "simulation");',
                              'let x = option_env!("CARGO_CFG_PLATFORM");',
                              'let x = option_env!("NXRS_PLATFORM");'):
                with self.subTest(module=module, selection=selection):
                    path = self.write('hal/demo/src/' + module, selection)
                    self.assertTrue(self.errors())
                    path.unlink()

    def test_os_adapter_rejects_board_and_chip_dependencies(self):
        shared = 'hal/demo/src/platform/nuttx/ffi/memory.c'
        for source in (
            '#if defined(CONFIG_ARCH_CHIP_ESP32S3)\n#endif',
            '#if defined(CONFIG_ARCH_BOARD_CUSTOM)\n#endif',
            'int f(void) { return esp_spiram_allocable_vaddr_start(); }',
            '#include <arch/chip/tie.h>',
            '#include <arch/board/board.h>',
            '#include <arch/board.h>',
            '#include "chips/esp32s3/memory.c"',
            '#include "boards/esp32s3-m5-cores3/memory.c"',
        ):
            with self.subTest(source=source):
                path = self.write(shared, source)
                self.assertTrue(any('shared OS HAL' in error for error in self.errors()))
                path.unlink()
        for cfg in ('target_arch = "xtensa"', 'feature = "esp32s3"',
                    'board = "cores3"', 'feature = "board-revision-b"'):
            with self.subTest(cfg=cfg):
                path = self.write('hal/demo/src/platform/nuttx/mod.rs', f'#[cfg({cfg})] fn f() {{}}')
                self.assertTrue(any('shared OS HAL' in error for error in self.errors()))
                path.unlink()

        chip = 'hal/demo/src/platform/nuttx/ffi/chips/esp32s3/memory.c'
        board = 'hal/demo/src/platform/nuttx/ffi/boards/esp32s3-m5-cores3/memory.c'
        self.write(chip, 'int f(void) { return esp_spiram_allocable_vaddr_start(); }')
        self.write(board, '#include <arch/board/board.h>')
        self.write(shared, '// esp_spiram_allocable_vaddr_start is chip-private.\n'
                   'int f(void *p) { return umm_heapmember(p); }')
        self.write('hal/ffi-boundaries.toml', ''.join(
            f'[[bridge]]\npath = "{path}"\nkind = "abi"\nreason = "Fixture."\n'
            for path in (shared, chip, board)
        ))
        self.assertEqual(self.errors(), [])

    def test_platform_identifier_is_not_a_selection_flag(self):
        self.write('hal/demo/src/api.rs', '#[cfg(test)] fn platform() {}')
        self.assertEqual(self.errors(), [])

    def test_core_only_contract_gate_does_not_allow_runtime_platform_selection(self):
        gate = '#[cfg(not(target_os = "none"))]'
        path = self.write('hal/demo/src/api.rs', gate + ' fn handle() {}')
        self.assertEqual(self.errors(), [])
        path.write_text(gate + ' fn handle() { let _ = cfg!(target_os = "linux"); }')
        self.assertTrue(self.errors())
        path.unlink()
        self.write('hal/demo/src/worker.rs', gate + ' fn run() {}')
        self.assertTrue(self.errors())

    def test_radio_selection_stays_in_the_selector(self):
        self.write('hal/wifi/src/lib.rs', '#![cfg_attr(target_os = "none", no_std)]\nmod platform;')
        selector = self.write('hal/wifi/src/platform/mod.rs', '''
            #[cfg(platform = "nuttx")]
            #[path = "../worker/mod.rs"]
            mod worker;
            cfg_if::cfg_if! {
                if #[cfg(platform = "nuttx")] { mod nuttx; use nuttx as selected; }
                else { mod unbound; use unbound as selected; }
            }
            pub(crate) use selected::open;
        ''')
        self.assertEqual(self.errors(), [])
        path = self.write('hal/wifi/src/lib.rs', '#[cfg(platform = "nuttx")] mod worker;')
        self.assertTrue(any('radio platform selection belongs' in error for error in self.errors()))
        path.write_text('mod platform;')
        selector.write_text(selector.read_text().replace('mod nuttx;', '#[path = "../nuttx.rs"] mod nuttx;'))
        self.assertTrue(self.errors())

    def test_rust_foreign_declarations_require_the_owning_ffi_directory(self):
        bindings = 'unsafe extern "C" { fn device(); }'
        source = self.write('hal/demo/src/platform/nuttx/mod.rs', bindings)
        self.assertTrue(any('Rust FFI declarations' in error for error in self.errors()))
        source.write_text('mod ffi; pub extern "C" fn native_callback() {}')
        self.write('hal/demo/src/platform/nuttx/ffi/mod.rs', bindings)
        self.assertEqual(self.errors(), [])

    def write_declarative_imu(self):
        self.write('platform/device/src/nuttx/imu.rs', '''
            include!(concat!(env!("OUT_DIR"), "/imu_config.rs"));
            macro_rules! declare_device {
                static $name: Instance<$sensor, $resources> = Instance::new(
                    |trace| $open($binding, trace), |bus, settings| {
                    <$sensor>::from_interface(bus.try_into()?, Delay, settings)
                });
            }
        ''')
        self.write('hal/imu/src/platform/nuttx/instance.rs', """
            device::Device::open(config, self.irq_path, trace, &self.state, open, initialize);
            state: DeviceState,
            storage: Mutex<Option<device::Device<S>>>,
            let delivery = (sink, Retained(self));
            session::start(session::ACQUISITION_STACK_BYTES, cancel, delivery, run)
        """)
        self.write('tools/build-support/cargo/composition.rs', '''
            fn main() {
                nxrs_build_support::configure_composition().unwrap_or_else(|error| panic!("{error}"));
            }
        ''')
        self.write('platform/device/Cargo.toml', '''
            [package]
            name = "device"
            build = "../../tools/build-support/cargo/composition.rs"
            [features]
            imu = []
            [package.metadata.nxrs]
            device-capabilities = ["imu"]
            [target.'cfg(target_os = "nuttx")'.dependencies]
            sensor = { package = "bmi270", path = "../../driver/bmi270", optional = true }
        ''')
        self.write('driver/bmi270/Cargo.toml', '''
            [package]
            name = "bmi270"
            [package.metadata.nxrs]
            bindings = ["bindings.toml"]
            [package.metadata.nxrs.device]
            capability = "imu"
        ''')
        self.write('driver/bmi270/bindings.toml', '''
            version = 2
            [[binding]]
            compatible = "bosch,bmi270"
            bus = "i2c"
            implementation = "Bmi270"
        ''')

    def test_sensor_generation_uses_declarative_package_inputs(self):
        self.write_declarative_imu()
        self.assertEqual(CHECK.inspect_generated_imu_factory(self.root), [])
        build = self.root / 'tools/build-support/cargo/composition.rs'
        generic = build.read_text()
        build.write_text(generic.replace('configure_composition()', 'configure_composition_with(emit)'))
        self.assertTrue(any('generic shared-preparation' in error
                            for error in CHECK.inspect_generated_imu_factory(self.root)))
        build.write_text(generic)
        emitter = self.write('platform/device/build/emit.rs', 'fn emit() {}')
        self.assertTrue(any('host generation belongs' in error
                            for error in CHECK.inspect_generated_imu_factory(self.root)))
        emitter.unlink()
        self.assertEqual(CHECK.inspect_generated_imu_factory(self.root), [])

    def test_generated_sensor_include_matches_its_resource_contract(self):
        self.write_declarative_imu()
        provider = self.root / 'platform/device/src/nuttx/imu.rs'
        provider.write_text(provider.read_text().replace('imu_config.rs', 'other.rs'))
        self.assertTrue(any('declared generated output' in error
                            for error in CHECK.inspect_generated_imu_factory(self.root)))
        provider.write_text(provider.read_text().replace('other.rs', 'imu_config.rs'))
        manifest = self.root / 'driver/bmi270/Cargo.toml'
        manifest.write_text(manifest.read_text().replace('bindings.toml', '../outside.toml'))
        self.assertTrue(any('package-relative' in error
                            for error in CHECK.inspect_generated_imu_factory(self.root)))

    def test_generated_imu_keeps_the_current_checked_in_constructor_boundary(self):
        self.write_declarative_imu()
        nuttx = self.root / 'platform/device/src/nuttx/imu.rs'
        nuttx.write_text(nuttx.read_text() + '\ntype Bmi270 = sensor::Bmi270<Bus, Delay>;\n')
        self.assertTrue(any('generate driver types' in error
                            for error in CHECK.inspect_generated_imu_factory(self.root)))

    def test_static_devices_cannot_regress_to_global_or_descriptor_only_ownership(self):
        self.write_declarative_imu()
        instance = self.root / 'hal/imu/src/platform/nuttx/instance.rs'
        original = instance.read_text()
        for removed in ['storage: Mutex<Option<device::Device<S>>>', 'state: DeviceState',
                        'session::start', 'Retained(self)', 'device::Device::open']:
            instance.write_text(original.replace(removed, 'missing'))
            self.assertTrue(any('guarded worker retirement' in error for error in CHECK.inspect_generated_imu_factory(self.root)))
        instance.write_text(original)
        self.write('hal/imu/src/platform/nuttx/device.rs', 'static OWNED: AtomicU8 = AtomicU8::new(0);')
        self.assertTrue(any('global device ownership' in error for error in CHECK.inspect_generated_imu_factory(self.root)))

    def test_hal_cannot_reintroduce_concrete_sensor_wiring(self):
        self.write_declarative_imu()
        self.write('hal/imu/src/lib.rs', 'use bmi270::Bmi270;')
        self.assertTrue(any('concrete sensor wiring' in error
                            for error in CHECK.inspect_generated_imu_factory(self.root)))
        self.write('hal/imu/src/lib.rs', '')
        self.write('hal/imu/Cargo.toml', '[package.metadata.nxrs]\nbindings = ["bindings.toml"]\n')
        self.assertTrue(any('concrete bindings belong' in error
                            for error in CHECK.inspect_generated_imu_factory(self.root)))

    def test_sensor_bindings_require_a_normal_optional_driver_dependency(self):
        self.write_declarative_imu()
        self.assertEqual(CHECK.inspect_generated_imu_factory(self.root), [])
        manifest = self.root / 'platform/device/Cargo.toml'
        manifest.write_text(manifest.read_text().replace('.dependencies]', '.dev-dependencies]'))
        self.assertTrue(any('optional Cargo path dependency' in error
                            for error in CHECK.inspect_generated_imu_factory(self.root)))

    def test_gnss_uses_driver_declarations_and_retains_canonical_ownership(self):
        for relative in ("platform/device/Cargo.toml", "tools/build-support/cargo/composition.rs",
                         "platform/device/src/nuttx/gnss.rs", "hal/gnss/Cargo.toml",
                         "hal/gnss/src/platform/nuttx/mod.rs"):
            self.write(relative, (ROOT / relative).read_text())
        manifest = tomllib.loads((ROOT / "platform/device/Cargo.toml").read_text())
        for target in manifest.get("target", {}).values():
            for dependency in target.get("dependencies", {}).values():
                if isinstance(dependency, dict) and dependency.get("path", "").startswith("../../"):
                    directory = (ROOT / "platform/device" / dependency["path"]).resolve()
                    for source in (directory / "Cargo.toml", directory / "bindings.toml"):
                        if source.is_file():
                            self.write(source.relative_to(ROOT), source.read_text())
        self.assertEqual(CHECK.inspect_generated_imu_factory(self.root), [])
        runtime = self.root / "hal/gnss/src/platform/nuttx/mod.rs"
        original = runtime.read_text()
        runtime.write_text(original.replace("Retained(self)", "()"))
        self.assertTrue(any("canonical state" in e for e in CHECK.inspect_generated_imu_factory(self.root)))
        runtime.write_text(original)
        manifest = self.root / "hal/gnss/Cargo.toml"
        manifest.write_text(manifest.read_text().replace("[dependencies]", "[dependencies]\nnxrs-ubx-driver = { path = \"../../driver/ubx\" }"))
        self.assertTrue(any("concrete receiver construction" in e for e in CHECK.inspect_generated_imu_factory(self.root)))

    def test_platform_wiring_and_ordinary_test_selection_are_allowed(self):
        self.write('hal/demo/src/lib.rs', '#[cfg(target_os = "linux")] mod selected;')
        self.write('hal/demo/src/worker.rs', '#[cfg(test)] mod tests; // no target_os selection\n')
        self.assertEqual(self.errors(), [])

    def test_internal_c_protocol_is_rejected_but_sdk_callbacks_and_test_shims_are_allowed(self):
        for symbol in ('host_wifi_open', 'host_ble_scan_get', 'nxrs_host_wifi_open', 'nxrs_host_ble_scan_get',
                       'nxrs_ble_gatt_submit', 'nxrs_ble_peer_lookup_rust'):
            with self.subTest(symbol=symbol):
                path = self.write('hal/demo/src/platform/backend.rs',
                                  f'extern "C" {{ fn {symbol}(); }}')
                self.assertTrue(any('typed Rust' in error for error in self.errors()))
                path.unlink()
        self.write('tests/host/radio_shims/backend.rs',
                   'pub extern "C" fn nxrs_ble_gatt_submit() {}')
        self.write('hal/demo/src/platform/backend.rs',
                   'pub extern "C" fn nxrs_ble_sdk_complete() {}')
        self.assertEqual(self.errors(), [])

    def test_unlisted_native_sources_and_stale_entries_fail(self):
        path = self.write('hal/demo/src/platform/nuttx/ffi/glue.c', 'int device(void) { return 0; }')
        self.assertTrue(self.errors())
        self.write('hal/ffi-boundaries.toml', '[[bridge]]\npath="hal/demo/src/platform/nuttx/ffi/glue.c"\nkind="abi"\nreason="Target ioctl ABI"\n')
        self.assertEqual(self.errors(), [])
        path.unlink()
        self.assertTrue(self.errors())

    def test_retired_provider_tree_and_ambiguous_native_selection_are_rejected(self):
        for directory in ('providers', 'platform/native'):
            path = self.write('hal/demo/src/' + directory + '/mod.rs', 'fn implementation() {}')
            self.assertTrue(self.errors())
            path.unlink()
            path.parent.rmdir()

    def test_std_cannot_return_as_a_platform_or_shared_provider_directory(self):
        path = self.write('platform/std/profile.toml', '[hal]\n')
        self.assertTrue(self.errors())
        path.unlink()
        path = self.write('hal/demo/src/platform/std/mod.rs', 'fn f() {}')
        self.assertTrue(self.errors())

    def test_parallel_ffi_tree_is_rejected_even_when_inventoried(self):
        self.write('hal/demo/ffi/nuttx/glue.c', 'int device(void) { return 0; }')
        self.write('hal/ffi-boundaries.toml', '[[bridge]]\npath="hal/demo/ffi/nuttx/glue.c"\nkind="abi"\nreason="Target ioctl ABI"\n')
        self.assertTrue(any('beside its owning Rust provider' in error for error in self.errors()))

    def test_shared_tls_sdk_is_still_limited_to_native_abi_glue(self):
        name = 'shared/tls/src/sdk/ffi/sdk.c'
        self.write('hal/ffi-boundaries.toml', f'[[bridge]]\npath="{name}"\nkind="abi"\nreason="PSA header constants/layout"\n')
        source = self.write(name, 'unsigned context_size(void) { return sizeof(void *); }')
        self.assertEqual(self.errors(), [])
        source.write_text('void *context(void) { return calloc(1, 32); }')
        self.assertTrue(any('ordinary I/O/runtime' in error for error in self.errors()))

    def test_driver_and_sdk_build_packages_retain_native_inventory_and_behavior_checks(self):
        for name in ('driver/linux/gio/src/platform/linux/ffi/gio.c',
                     'shared/acquisition/src/platform/nuttx/ffi/events.c',
                     'tools/detector-build-support/src/ffi/compat.hpp'):
            with self.subTest(path=name):
                source = self.write(name, 'unsigned sdk_constant(void) { return 1; }')
                self.assertTrue(any('documented ABI boundary' in error for error in self.errors()))
                self.write('hal/ffi-boundaries.toml', f'[[bridge]]\npath="{name}"\nkind="abi"\nreason="SDK header translation"\n')
                self.assertEqual(self.errors(), [])
                source.write_text('void *hidden_worker(void) { return pthread_create(0); }')
                self.assertTrue(any('ordinary I/O/runtime' in error for error in self.errors()))
                source.unlink()
                self.assertTrue(any('stale native boundary' in error for error in self.errors()))
                self.write('hal/ffi-boundaries.toml', '')

    def test_driver_and_sdk_glue_cannot_move_outside_the_owning_source_module(self):
        for name in ('driver/linux/gio/ffi/gio.c', 'shared/acquisition/ffi/nuttx/events.c',
                     'tools/detector-build-support/compat.hpp'):
            with self.subTest(path=name):
                source = self.write(name, 'unsigned sdk_constant(void) { return 1; }')
                self.write('hal/ffi-boundaries.toml', f'[[bridge]]\npath="{name}"\nkind="abi"\nreason="SDK header translation"\n')
                self.assertTrue(any('beside its owning Rust provider' in error for error in self.errors()))
                source.unlink()
                self.write('hal/ffi-boundaries.toml', '')

    def test_scalar_bridge_cannot_hide_ordinary_posix_or_runtime_behavior(self):
        self.write('hal/ffi-boundaries.toml', '[[bridge]]\npath="hal/demo/src/platform/nuttx/ffi/glue.c"\nkind="abi"\nreason="Target ioctl ABI"\n')
        for call in ('open', 'write', 'ftruncate', 'socket', 'pthread_create', 'calloc', 'g_thread_try_new', 'g_usleep', 'clock_gettime'):
            with self.subTest(call=call):
                self.write('hal/demo/src/platform/nuttx/ffi/glue.c', f'int wrapped(void) {{ return {call}(0); }}')
                self.assertTrue(self.errors())

    def test_migration_exceptions_are_rejected_even_with_matching_snapshots(self):
        source = 'void legacy(void) { retry(); }\n'
        path = self.write('hal/demo/src/platform/nuttx/ffi/legacy.c', source)
        digest = hashlib.sha256(source.encode()).hexdigest()
        self.write('hal/ffi-boundaries.toml', f'[[bridge]]\npath="hal/demo/src/platform/nuttx/ffi/legacy.c"\nkind="migration"\nreason="Move retry state into Rust"\nsha256="{digest}"\n')
        self.assertTrue(self.errors())
        path.write_text(source + 'void more_behavior(void) {}\n')
        self.assertTrue(self.errors())
        path.unlink()
        self.write('hal/ffi-boundaries.toml', '')
        self.assertEqual(self.errors(), [])


# Structural checks complement compilation and the architecture audit. They do
# not infer runtime capabilities or replace Cargo dependency resolution.
def code(text):
    return re.sub(r'//[^\n]*|/\*.*?\*/', '', text, flags=re.S)


def exports(text):
    return re.findall(r'\bpub(?:\([^)]*\))?\s+use\s+([^;]+);', code(text))


def wiring_errors(root, selector):
    errors = []
    root = code(root)
    selector = code(selector)
    for export in exports(root):
        if re.search(r'\b(?:platform|selected)::', export) and '*' in export:
            errors.append('crate root must name its backend exports')
    if re.search(r'\bpub(?:\([^)]*\))?\s+mod\s+platform\b', root):
        errors.append('platform namespace must remain private')
    if re.search(r'#\s*\[\s*path\s*=\s*"platform/', root):
        errors.append('injected provider sources belong in test_support.rs')
    selected = exports(selector)
    modules = set(re.findall(r'\bmod\s+(\w+)\s*;', selector))
    aliases = {f'{name} as selected' for name in modules if name != 'selected'}
    aliases.update(f'crate::{name} as selected' for name in re.findall(r'\bmod\s+(\w+)\s*;', root))
    selected_aliases = re.findall(r'\buse\s+((?:crate::)?\w+\s+as\s+selected)\s*;', selector)
    named = r'selected::(?:[A-Za-z_]\w*|\{\s*[A-Za-z_]\w*(?:\s*,\s*[A-Za-z_]\w*)*\s*,?\s*\})'
    if not selected or any(not (re.fullmatch(named, item.strip()) or item.strip() == 'selected as construction' or item.strip() in aliases) for item in selected):
        errors.append('selector must export named selected items only')
    if (any(alias not in aliases for alias in selected_aliases)
            or not ('selected' in modules or any(alias in aliases for alias in selected_aliases))):
        errors.append('selector must select a source module')
    if re.search(r'\b(?:fn|impl|struct|enum|trait)\b|\bmod\s+\w+\s*\{', selector):
        errors.append('selector must not implement behavior')
    return errors


def capabilities(root):
    workspace = tomllib.loads((root / 'Cargo.toml').read_text())['workspace']
    directories = {directory for pattern in workspace['members'] for directory in root.glob(pattern) if directory.is_dir()}
    for directory in sorted(directories):
        manifest = tomllib.loads((directory / 'Cargo.toml').read_text())
        metadata = manifest.get('package', {}).get('metadata', {}).get('nxrs', {})
        if metadata.get('kind') == 'capability':
            yield directory


class WiringNegativeControls(unittest.TestCase):
    ROOT = 'mod api; mod platform; pub use api::*; pub use platform::open;'
    SELECTOR = ('cfg_if::cfg_if! { if #[cfg(platform = "nuttx")] '
                '{ mod nuttx; use nuttx as selected; } else '
                '{ mod unbound; use unbound as selected; } } pub use selected::open;')

    def test_explicit_api_and_named_selected_exports_are_allowed(self):
        self.assertEqual(wiring_errors(self.ROOT, self.SELECTOR), [])
        self.assertEqual(wiring_errors('mod platform; pub use platform::construction;',
                                       self.SELECTOR.replace('selected::open', 'selected as construction')), [])
        self.assertEqual(wiring_errors(self.ROOT + 'mod model;',
                                       self.SELECTOR.replace('mod nuttx; use nuttx as selected;', 'use crate::model as selected;')), [])
        self.assertEqual(wiring_errors(self.ROOT, self.SELECTOR + '\n#[cfg(platform = "mock")] pub use selected::{Mock, FORMAT};'), [])

    def test_backend_globs_in_roots_are_rejected(self):
        for export in ('pub use platform::*;', 'pub use self::platform::{open, *};'):
            with self.subTest(export=export):
                self.assertIn('crate root must name its backend exports', wiring_errors(self.ROOT + export, self.SELECTOR))

    def test_selector_globs_and_unrelated_exports_are_rejected(self):
        for export in ('pub use selected::*;', 'pub use other::open;', 'pub use selected::{open, other::Type};'):
            with self.subTest(export=export):
                self.assertIn('selector must export named selected items only', wiring_errors(self.ROOT, 'mod selected;' + export))

    def test_selector_implementations_are_rejected(self):
        for body in ('fn open() {}', 'struct Placeholder;', 'impl Camera for Placeholder {}', 'mod fallback {}'):
            with self.subTest(body=body):
                self.assertIn('selector must not implement behavior', wiring_errors(self.ROOT, self.SELECTOR + body))

    def test_missing_selection_and_exports_are_rejected(self):
        self.assertTrue(wiring_errors(self.ROOT, ''))
        self.assertTrue(wiring_errors(self.ROOT, 'mod selected;'))
        self.assertTrue(wiring_errors(self.ROOT, 'pub use selected::open;'))
        self.assertTrue(wiring_errors(self.ROOT, 'use crate::missing as selected; pub use selected::open;'))
        self.assertTrue(wiring_errors(self.ROOT, 'mod unbound; use unbound as selected; use missing as selected; pub use selected::open;'))

    def test_public_backend_namespace_and_root_injection_are_rejected(self):
        self.assertIn('platform namespace must remain private', wiring_errors('pub mod platform;', self.SELECTOR))
        self.assertIn('injected provider sources belong in test_support.rs', wiring_errors('#[path = "platform/nuttx/mod.rs"] mod witness;', self.SELECTOR))

    def test_comments_do_not_trigger_rules(self):
        self.assertEqual(wiring_errors(self.ROOT + '// pub use platform::*;\n', self.SELECTOR + '/* fn open() {} */'), [])

    def test_inventory_follows_workspace_metadata_not_a_named_hal_list(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            (root / 'Cargo.toml').write_text('[workspace]\nmembers=["hal/*","shared/*"]\n')
            for name, metadata in [('hal/new-device', '[package.metadata.nxrs]\nkind="capability"\n'), ('shared/native-support', '[package.metadata.nxrs]\nkind="capability"\n'), ('shared/data', '')]:
                path = root / name
                path.mkdir(parents=True)
                (path / 'Cargo.toml').write_text('[package]\nname="fixture"\n' + metadata)
            self.assertEqual(list(capabilities(root)), [root / 'hal/new-device', root / 'shared/native-support'])


class RepositoryHalOrganization(unittest.TestCase):
    def test_every_hal_has_explicit_api_and_selection_boundaries(self):
        directories = list(capabilities(ROOT))
        self.assertTrue(directories, 'HAL inventory is empty')
        for directory in directories:
            with self.subTest(hal=directory.name):
                root = directory / 'src/lib.rs'
                selector = directory / 'src/platform/mod.rs'
                self.assertTrue(root.is_file())
                self.assertTrue(selector.is_file())
                self.assertEqual(wiring_errors(root.read_text(), selector.read_text()), [])
                support = directory / 'src/test_support.rs'
                if support.exists():
                    wiring = code(root.read_text()) + code(selector.read_text())
                    self.assertRegex(wiring, r'#\[cfg\(test\)\]\s*(?:#\[path = "\.\./test_support\.rs"\]\s*)?mod test_support;')
        print(f'HAL organization: {len(directories)} capabilities checked')


if __name__ == '__main__':
    unittest.main()
