"""Cargo firmware frontend and NuttX platform-profile checks."""
from __future__ import annotations

import copy

from pathlib import Path
import importlib.util
import json
from itertools import product
import shlex
import subprocess
import tempfile
import tomllib
import unittest

ROOT = Path(__file__).resolve().parents[2]
PLATFORMS = ROOT / "platform"
WROOM = PLATFORMS / "nuttx/esp32s3/wroom/profiles"
FIXTURES = ROOT / "tests/profiles"
_SPEC = importlib.util.spec_from_file_location('platform_config', ROOT / 'tools/platform_config.py')
PLATFORM_CONFIG = importlib.util.module_from_spec(_SPEC)
_SPEC.loader.exec_module(PLATFORM_CONFIG)

# An independent expected inventory, not discovery using the frontend under test.
# Keep exact equality so missing, duplicate and unexpected apps cannot pass.
FIRMWARE_APPS = {
    "home-cam": ("home-cam", "home-cam", "home_cam", 32768),
    "motion-tracker": ("motion-tracker", "motion-tracker", "motion_tracker", 24576),
    "microduck": ("microduck", "microduck", "microduck", 16384),
    "smartwatch": ("smartwatch", "smartwatch", "smartwatch", 12288),
    "voice-wearable": ("voice-wearable", "voice-wearable", "voice_wearable", 24576),
    "event-demo": ("event-demo", "event-demo", "event_demo", 65536),
    "dual-imu-demo": ("dual-imu-demo", "dual-imu-demo", "dual_imu_demo", 65536),
    "std-demo": ("std-demo", "std-demo", "std_demo", 65536),
    "ao-stress": ("ao-stress", "ao-stress", "ao_stress", 65536),
}
def firmware_profiles():
    paths = [*PLATFORMS.glob("**/profile.toml"), *PLATFORMS.glob("**/profiles/*.toml"),
             *FIXTURES.glob("*.toml")]
    for path in sorted(paths):
        if path.name.endswith(".overlay.toml"):
            # *.overlay.toml files modify a profile; they are not profiles.
            continue
        name = tomllib.loads(path.read_text())["name"] if path.name == "profile.toml" else path.stem
        if PLATFORM_CONFIG.resolve(name).get("board"):
            yield name, path

APP_OWNED = (
    "NXRS_DEPLOYMENT",
    "NXRS_OUT_REL",
    "NXRS_APP_MANIFEST",
    "NXRS_APP_PACKAGE",
    "NXRS_APP_BIN",
    "NXRS_APP_COMMAND",
    "NXRS_APP_PRIORITY",
    "NXRS_APP_STACKSIZE",
)


def native_settings(profile):
    config = profile.get("kconfig", {})
    return {**config.get("values", {}),
            **profile.get("resolved-nuttx-resources", {}).get("kconfig", {})}


class FirmwareFrontendTests(unittest.TestCase):
    def assert_native(self, config, *settings):
        for setting in settings:
            name, value = setting.removeprefix("CONFIG_").split("=", 1)
            self.assertEqual(config.get(name), value, name)

    def test_native_ram_timer_profile_keeps_internal_memory_observation_controls(self):
        profile = PLATFORM_CONFIG.resolve("esp32s3-ram-native-baseline")
        self.assertEqual(profile["hal"], {})
        self.assert_native(native_settings(profile), "USEC_PER_TICK=1000",
                           "MQ_MAXMSGSIZE=248", "STACK_COLORATION=y", "ESP32S3_USBSERIAL=y",
                           "ESP32S3_SPIRAM=n", "SMP=n", "NET=n")

    def test_invalid_diagnostic_symbols_fail_before_build_inputs_are_touched(self):
        for option, symbol in product(
                ("--kconfig-enable", "--kconfig-disable"),
                ("", "lowercase", "FOO BAR", "FOO=1", "-FOO")):
            with self.subTest(option=option, symbol=symbol):
                result = subprocess.run(
                    ["bash", str(ROOT / 'tools/build-nuttx-std-app.sh'),
                     option, symbol], cwd=ROOT, text=True,
                    capture_output=True, timeout=5)
                self.assertNotEqual(result.returncode, 0)
                self.assertIn("Invalid Kconfig symbol:", result.stderr)

    def test_omitted_diagnostic_symbols_keep_normal_argument_validation(self):
        result = subprocess.run(
            ["bash", str(ROOT / 'tools/build-nuttx-std-app.sh')], cwd=ROOT,
            text=True, capture_output=True, timeout=5)
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("choose one --app or --manifest-path", result.stderr)
        self.assertNotIn("unbound", result.stderr)

    def test_valid_diagnostic_symbols_reach_normal_argument_validation(self):
        result = subprocess.run(
            ["bash", str(ROOT / 'tools/build-nuttx-std-app.sh'),
             "--kconfig-enable", "RP23XX_CYW43439_READ_OBSERVER",
             "--kconfig-enable", "NET_STATISTICS",
             "--kconfig-disable", "NSH_NETINIT",
             "--kconfig-disable", "NETUTILS_NETINIT"], cwd=ROOT,
            text=True, capture_output=True, timeout=5)
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("choose one --app or --manifest-path", result.stderr)
        self.assertNotIn("Invalid Kconfig symbol", result.stderr)

    def test_conflicting_diagnostic_symbols_fail_before_build_inputs_are_touched(self):
        result = subprocess.run(
            ["bash", str(ROOT / 'tools/build-nuttx-std-app.sh'),
             "--kconfig-enable", "NSH_NETINIT", "--kconfig-disable", "NSH_NETINIT"],
            cwd=ROOT, text=True, capture_output=True, timeout=5)
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("Conflicting Kconfig request: NSH_NETINIT", result.stderr)

    def test_workflows_do_not_invoke_retired_provider_selection_cli(self):
        for workflow in (ROOT / '.github/workflows').glob('*.yml'):
            with self.subTest(workflow=workflow.name):
                text = workflow.read_text()
                self.assertNotIn('--execution-platform', text)
                self.assertNotIn('--hal-feature', text)

    def cargo_firmware(self, *args: str) -> subprocess.CompletedProcess[str]:
        return subprocess.run(
            ["cargo", "+1.100.0", "firmware", *args],
            cwd=ROOT,
            check=True,
            capture_output=True,
            text=True,
            timeout=60,
        )

    def test_tracker_sil_reuses_physical_network_budgets(self):
        overlay = PLATFORMS / "nuttx/esp32s3/cores3/profiles/tracker-network-resources.overlay.toml"
        expected = {key: str(value) for key, value in
                    tomllib.loads(overlay.read_text())["kconfig"]["values"].items()}
        for name in ("m5stack-cores3-dual-imu", "m5stack-cores3-stamp-catm",
                     "esp32s3-qemu-tracker-coexist", "esp32s3-qemu-tracker-diagnostics"):
            with self.subTest(profile=name):
                actual = native_settings(PLATFORM_CONFIG.resolve(name))
                self.assertEqual({key: actual[key] for key in expected}, expected)

    def test_esp32s3_station_profiles_share_radio_reservations(self):
        for name in ("m5stack-cores3-dual-imu", "m5stack-cores3-tracker",
                     "m5stack-cores3-tracker-fota", "esp32s3-camera-stream-startup", "m5stack-cores3-camera",
                     "m5stack-cams3-5mp"):
            with self.subTest(profile=name):
                self.assert_native(native_settings(PLATFORM_CONFIG.resolve(name)),
                                   "ESP32S3_RADIO_BUFFER_POOLS=y",
                                   "ESPRESSIF_WIFI_STATIC_TX_BUFFER=y",
                                   "ESPRESSIF_WIFI_DYNAMIC_TX_BUFFER=n",
                                   "ESPRESSIF_WIFI_DYNAMIC_RX_BUFFER_NUM=8",
                                   "NETUTILS_DHCPC_PREALLOC_CLIENTS=1")
        ble_only = native_settings(PLATFORM_CONFIG.resolve("m5stack-cores3-microduck"))
        self.assertNotIn("ESP32S3_RADIO_BUFFER_POOLS", ble_only)
        self.assertNotIn("NETUTILS_DHCPC_PREALLOC_CLIENTS", ble_only)

    def test_emulator_profiles_reuse_native_device_composition(self):
        physical = "esp32s3-devkit-imu-qualification"
        emulated = "esp32s3-devkit-imu-qemu"
        for sensor_overlay, emulator_overlay, implementation, binding in (
            (None, None, "Bmi270", "qemu_i2c"),
            ("bmi270-spi.toml", "spi.overlay.toml", "Bmi270Spi", "qemu_spi"),
            ("lsm6dso.toml", "lsm6dso.overlay.toml", "Lsm6dso", "qemu_i2c"),
            ("lsm6dso-spi.toml", "lsm6dso-spi.overlay.toml", "Lsm6dsoSpi", "qemu_spi"),
        ):
            with self.subTest(implementation=implementation):
                sensor_args = [] if sensor_overlay is None else [
                    "--overlay", f"tests/nuttx-std/imu-qualification/overlays/{sensor_overlay}"]
                fixture_args = [] if emulator_overlay is None else [
                    "--overlay", f"tests/nuttx-std/imu-qemu/{emulator_overlay}"]
                real = json.loads(self.cargo_firmware("profile", "--platform", physical, *sensor_args).stdout)
                model = json.loads(self.cargo_firmware("profile", "--platform", emulated,
                                                        *sensor_args, *fixture_args).stdout)
                self.assertIn("init", real)
                self.assertNotIn("init", model)  # QEMU runs the firmware through the shell.
                self.assertNotIn("build", model)
                for field in ("board", "target", "crossdev", "machine", "math"):
                    self.assertEqual(real[field], model[field])
                for profile in (real, model):
                    self.assertEqual(profile["hal"]["imu"], "nuttx")
                    self.assertEqual(profile["resolved-composition"]["graph"]["imu_implementation"], implementation)
                real_graph = real["resolved-composition"]["graph"]
                model_graph = model["resolved-composition"]["graph"]
                real_device = real_graph["devices"][real_graph["aliases"]["imu"]]
                model_device = model_graph["devices"][model_graph["aliases"]["imu"]]
                self.assertEqual({k: v for k, v in real_device.items() if k != "wake"},
                                 {k: v for k, v in model_device.items() if k != "wake"})
                resource = model["resolved-nuttx-resources"]["selections"][model_device["bus"]]
                self.assertEqual(resource["binding"], binding)

        cores3 = PLATFORM_CONFIG.resolve("m5stack-cores3-dual-imu")
        for name, binding in (
            ("esp32s3-qemu-tracker-devices", "qemu_i2c"),
            ("nuttx-sim-tracker", "tracker_i2c"),
            ("nuttx-wasm-tracker-qualification", "tracker_i2c"),
        ):
            with self.subTest(profile=name):
                model = PLATFORM_CONFIG.resolve(name)
                for alias in ("imu", "imu_secondary", "battery", "gnss"):
                    self.assertEqual(cores3["aliases"][alias], model["aliases"][alias])
                    self.assertEqual(model["hal"]["imu" if alias == "imu_secondary" else alias], "nuttx")
                    a = cores3["devices"][cores3["aliases"][alias]]
                    b = model["devices"][model["aliases"][alias]]
                    for field in ("compatible", "bus", "address", "wake"):
                        self.assertEqual(a.get(field), b.get(field))
                self.assertEqual(model["resolved-nuttx-resources"]["selections"]["sensor_bus"]["binding"], binding)

        watch = PLATFORM_CONFIG.resolve("nrf5340-dk-smartwatch")
        for name, alias in (("nuttx-sim-temperature", "temperature"),
                            ("nuttx-sim-smartwatch-history", "temperature"),
                            ("nuttx-sim-ppg", "ppg"),
                            ("nuttx-sim-smartwatch-optical", "ppg")):
            model = PLATFORM_CONFIG.resolve(name)
            self.assertEqual(model["hal"][alias], "nuttx")
            physical_device = watch["devices"][watch["aliases"][alias]]
            modeled_device = model["devices"][model["aliases"][alias]]
            # The modeled bus and wake route can differ. Chip settings remain shared.
            self.assertEqual({k: v for k, v in physical_device.items() if k not in ("bus", "wake")},
                             {k: v for k, v in modeled_device.items() if k not in ("bus", "wake")})

        nordic = PLATFORM_CONFIG.resolve("nrf52840-dk")
        for physical, emulated, alias in (
            ("nrf5340-dk-voice-offline", "nrf52840-dk-voice-renode", "battery"),
            ("nrf5340-dk-smartwatch", "nrf52840-dk-watch-renode", "temperature"),
        ):
            real = PLATFORM_CONFIG.resolve(physical)
            model = PLATFORM_CONFIG.resolve(emulated)
            self.assertEqual(model["board"], nordic["board"])
            self.assertEqual(model["target"], nordic["target"])
            self.assertEqual(model["hal"][alias], "nuttx")
            self.assertEqual(real["devices"][real["aliases"][alias]],
                             model["devices"][model["aliases"][alias]])
            device = model["devices"][model["aliases"][alias]]
            self.assertEqual(model["resolved-nuttx-resources"]["selections"][device["bus"]]["binding"], "i2c0")

    def test_platforms_are_declarative_and_own_hardware_not_app_policy(self):
        profiles = list(firmware_profiles())
        self.assertTrue(profiles)
        for profile_name, platform in profiles:
            with self.subTest(platform=profile_name):
                data = PLATFORM_CONFIG.resolve(profile_name)
                for key in ("board", "target", "crossdev", "machine", "image"):
                    self.assertIsInstance(data.get(key), str, f"{platform} missing {key}")
                    if key == "crossdev" and data["board"] == "sim:nsh":
                        self.assertEqual(data[key], "")
                    else:
                        self.assertTrue(data[key])
                features = data.get("hal")
                self.assertIsInstance(features, dict)
                # Hardware qualification does not implicitly select sensor mocks.
                cores3 = {"gnss": "nuttx", "imu": "nuttx"}
                expected = {"m5stack-cores3-gnss": cores3,
                            "m5stack-cores3-microduck": {"execution": "nuttx", "ble": "nuttx"},
                            "m5stack-cores3-microduck-dynamixel": {"execution": "nuttx", "ble": "nuttx"},
                            "m5stack-cores3-display": {"display": "nuttx"},
                            "cores3-microphone": {},
                            "m5stack-cores3-dual-imu": dict.fromkeys(
                                ("imu", "gnss", "console", "syslog", "display", "touch", "settings",
                                 "ble", "tls", "battery", "execution", "boot", "watchdog", "time", "wifi"), "nuttx",
                            ),
                            "cores3-imu-qualification": cores3,
                            "cores3-protected-qualification": cores3,
                            "esp32s3-devkit": {},
                            "esp32s3-devkit-qemu": {},
                            "esp32s3-qemu-microduck-dynamixel": {},
                            "esp32s3-retained-crash": {},
                            "esp32s3-devkit-imu": {"imu": "nuttx"},
                            "esp32s3-devkit-imu-qemu": {"imu": "nuttx", "gnss": "none"},
                            "esp32s3-devkit-imu-qualification": {"imu": "nuttx"},
                            "esp32s3-devkit-imu-protected-qualification": {"imu": "nuttx"},
                            "esp32s3-devkit-imu-sensor-reference": {"imu": "nuttx"},
                            "esp32s3-devkit-imu-protected-sensor-reference": {"imu": "nuttx"},
                            "esp32s3-service-footprint": {},
                            "esp32s3-ram-footprint": {},
                            "esp32s3-ram-native-baseline": {},
                            "esp32s3-sync-iram": {},
                            "esp32s3-mpsc": {},
                            "pico2w-mpsc": {},
                            "pico2w-std-qualification": {},
                            "nrf5340-dk": {},
                            "nrf5340-dk-ble": {"ble": "nuttx"},
                            "nrf5340-dk-buttons": {"button": "nuttx", "led": "nuttx"},
                            "nrf5340-dk-pdm": {"audio": "nuttx"},
                            "nrf5340-dk-lcd": {"display": "nuttx"},
                            "nrf5340-dk-imu": {"imu": "nuttx"},
                            "nrf5340-dk-voice-offline": dict.fromkeys(
                                ("audio", "button", "led", "battery", "flash", "settings"), "nuttx"),
                            "nrf5340-dk-voice-connected": dict.fromkeys(
                                ("audio", "button", "led", "battery", "flash", "settings", "ble", "tls"), "nuttx"),
                            "nrf5340-dk-smartwatch-connected": dict.fromkeys(
                                ("display", "imu", "ppg", "temperature", "battery", "flash", "settings", "ble", "tls"), "nuttx"),
                            "nrf5340-dk-rtc": {},
                            "nrf5340-recording-lab": {"flash": "nuttx"},
                            "nrf5340-dk-smartwatch": dict.fromkeys(
                                ("display", "imu", "ppg", "temperature", "battery", "flash", "settings"), "nuttx"),
                            "nrf52840-dk": {},
                            "nrf52840-dk-rtc": {},
                            "nrf52840-dk-pdm": {"audio": "nuttx"},
                            "nrf52840-dk-ble-renode": {"ble": "nuttx"},
                            "nrf52840-dk-watch-renode": dict.fromkeys(
                                ("display", "touch", "temperature", "flash", "settings"), "nuttx"),
                            "nrf52840-dk-voice-renode": dict.fromkeys(
                                ("audio", "button", "led", "battery", "flash", "settings"), "nuttx"),
                            "mps2-an521-std-overhead": {},
                            "mps2-an521-qemu": {},
                            "esp32s3-qemu-pulse-mock": {"pulse": "mock"},
                            "pico2w-peripherals": {"boot": "nuttx", "rtc": "nuttx", "watchdog": "nuttx", "flash": "nuttx", "pulse": "nuttx"},
                            "pico2w-pulse": {"boot": "nuttx", "rtc": "nuttx", "watchdog": "nuttx", "flash": "nuttx", "pulse": "nuttx"},
                            "esp32s3-userled": {"led": "nuttx"},
                            "esp32s3-peripherals": {"boot": "nuttx", "rtc": "nuttx", "watchdog": "nuttx", "flash": "nuttx", "pulse": "nuttx"},
                            "wroom-pulse": {"boot": "nuttx", "rtc": "nuttx", "watchdog": "nuttx", "flash": "nuttx", "pulse": "nuttx"},
                            "pico2-tls": {"tls": "nuttx"},
                            "esp32s3-camera": {"camera": "nuttx"},
                            "esp32s3-camera-stream": {"camera": "nuttx", "wifi": "nuttx", "detector": "nuttx"},
                            "esp32s3-camera-stream-single-core": {"camera": "nuttx", "wifi": "nuttx", "detector": "nuttx"},
                            "esp32s3-camera-stream-mcuboot": {"camera": "nuttx", "wifi": "nuttx", "detector": "nuttx", "tls": "nuttx", "boot": "nuttx", "flash": "nuttx"},
                            "esp32s3-camera-stream-startup": {"camera": "nuttx", "wifi": "nuttx", "detector": "nuttx", "tls": "nuttx", "boot": "nuttx", "flash": "nuttx", "watchdog": "nuttx", "settings": "nuttx", "console": "nuttx", "execution": "nuttx"},
                            "esp32s3-camera-stream-ssh": {"camera": "nuttx", "wifi": "nuttx", "detector": "nuttx", "tls": "nuttx", "boot": "nuttx", "flash": "nuttx", "watchdog": "nuttx", "settings": "nuttx", "ssh": "nuttx"},
                            "esp32s3-camera-stream-protected-build": {"camera": "nuttx", "wifi": "nuttx", "detector": "nuttx", "tls": "nuttx", "boot": "none", "flash": "none"},
                            "esp32s3-camera-stream-vww": {"camera": "nuttx", "wifi": "nuttx", "detector": "nuttx"},
                            "esp32s3-camera-stream-video": {"camera": "nuttx", "wifi": "nuttx", "detector": "none"},
                            "esp32s3-camera-tls": {"camera": "nuttx", "wifi": "nuttx", "detector": "none", "tls": "nuttx"},
                            "esp32s3-wifi": {"wifi": "nuttx"},
                            "esp32s3-ble": {"ble": "nuttx"},
                            "esp32s3-radio": {"wifi": "nuttx", "ble": "nuttx"},
                            "pico2w-radio": {"wifi": "nuttx", "ble": "nuttx"},
                            "pico2w-wifi": {"wifi": "nuttx"},
                            "pico2w-ble": {"ble": "nuttx"}}
                expected["wroom-pulse-smp-psram"] = expected["wroom-pulse"]
                for name, bindings in expected.items():
                    if name.startswith("esp32s3-camera-stream") or name == "esp32s3-camera-tls":
                        bindings.update(console="nuttx", execution="nuttx")
                expected["esp32s3-camera-microphone"] = {
                    **expected["esp32s3-camera-stream-startup"], "audio": "nuttx",
                }
                expected["m5stack-cores3-tracker"] = expected["m5stack-cores3-dual-imu"]
                expected["m5stack-cores3-tracker-fota"] = {
                    **expected["m5stack-cores3-tracker"], "flash": "nuttx",
                }
                expected["cores3-syslog-qualification"] = expected["m5stack-cores3-dual-imu"]
                expected["cores3-syslog-allocations"] = expected["cores3-syslog-qualification"]
                expected["cores3-main-radio-replay"] = expected["m5stack-cores3-dual-imu"]
                expected["cores3-tracker-development-pairing"] = expected["m5stack-cores3-dual-imu"]
                expected["cores3-radio-rapid-replay"] = expected["cores3-main-radio-replay"]
                expected["cores3-ble-progress-recovery"] = expected["cores3-main-radio-replay"]
                expected["m5stack-cores3-stamp-catm"] = {
                    **expected["m5stack-cores3-dual-imu"], "cellular": "nuttx",
                }
                tracker = dict.fromkeys(
                    ("battery", "console", "display", "gnss", "imu", "settings", "touch"), "nuttx",
                )
                expected["esp32s3-qemu-tracker"] = {**tracker, "cellular": "nuttx"}
                expected["esp32s3-qemu-tracker-upload"] = {
                    **expected["esp32s3-qemu-tracker"], "tls": "nuttx",
                }
                expected["esp32s3-qemu-tracker-ram-syslog"] = {
                    **expected["esp32s3-qemu-tracker-upload"], "syslog": "nuttx",
                }
                for name in ("mps2-an521-ram-syslog", "mps2-an521-syslog-allocations",
                             "esp32s3-qemu-ram-syslog-smp"):
                    expected[name] = {"syslog": "nuttx", "execution": "nuttx"}
                expected["esp32s3-qemu-tracker-coexist"] = {
                    **expected["esp32s3-qemu-tracker-upload"], "ble": "nuttx", "execution": "nuttx",
                    "boot": "nuttx", "watchdog": "nuttx",
                }
                expected["esp32s3-qemu-tracker-persistent"] = {
                    **expected["esp32s3-qemu-tracker-coexist"], "syslog": "nuttx",
                }
                expected["esp32s3-qemu-tracker-smp"] = expected["esp32s3-qemu-tracker-coexist"]
                expected["cores3-tracker-diagnostics"] = expected["m5stack-cores3-stamp-catm"]
                expected["esp32s3-qemu-tracker-diagnostics"] = expected["esp32s3-qemu-tracker-coexist"]
                expected["esp32s3-qemu-tracker-devices"] = tracker
                expected["esp32s3-qemu-tracker-dashboard"] = {**tracker, "ble": "nuttx", "tls": "nuttx"}
                expected["esp32s3-esp-emu-tracker"] = expected["esp32s3-qemu-tracker-dashboard"]
                expected["esp32s3-esp-emu-tracker-drive"] = expected["esp32s3-esp-emu-tracker"]
                expected["esp32s3-qemu-tracker-headless"] = {"imu": "nuttx"}
                expected["esp32s3-qemu-tracker-logging"] = expected["esp32s3-qemu-tracker-headless"]
                expected["nuttx-sim"] = {}
                expected["nuttx-sim-peripherals"] = dict.fromkeys(
                    ("boot", "flash", "rtc", "watchdog"), "nuttx")
                expected["nuttx-sim-tracker"] = expected["esp32s3-qemu-tracker-dashboard"]
                expected["nuttx-sim-lcddev"] = {"display": "nuttx"}
                expected["nuttx-sim-smartwatch"] = {"display": "nuttx", "touch": "nuttx"}
                expected["nuttx-sim-smartwatch-activity"] = {"display": "nuttx", "touch": "nuttx", "imu": "nuttx"}
                expected["nuttx-sim-smartwatch-optical"] = {**expected["nuttx-sim-smartwatch-activity"], "ppg": "nuttx"}
                expected["nuttx-sim-smartwatch-history"] = {
                    **expected["nuttx-sim-smartwatch-optical"], "temperature": "nuttx",
                    "flash": "nuttx", "settings": "nuttx",
                }
                expected["nuttx-sim-audio"] = {"audio": "nuttx"}
                expected["nuttx-sim-rpmsghci"] = {}
                expected["nuttx-sim-ppg"] = {"ppg": "nuttx"}
                expected["nrf5340-codec-comparison"] = {}
                expected["nuttx-sim-voice"] = {
                    "audio": "nuttx", "button": "nuttx", "led": "nuttx", "battery": "nuttx",
                    "flash": "nuttx", "settings": "nuttx",
                }
                expected["nuttx-sim-temperature"] = {"temperature": "nuttx"}
                expected["nuttx-wasm-tracker-qualification"] = expected["nuttx-sim-tracker"]
                expected["esp32s3-qemu-led-mock"] = {"led": "mock"}
                expected["esp32s3-qemu-persistence"] = {"settings": "nuttx"}
                for name in ("mps2-an521-time-sync", "mps2-an521-time-size", "esp32s3-time-sync"):
                    expected[name] = {"time": "nuttx"}
                expected["m5stack-cores3-camera-hardware"] = dict.fromkeys(
                    ("camera", "console", "detector", "execution", "tls", "wifi"), "nuttx",
                )
                expected["cores3-camera-qualification"] = {
                    **expected["m5stack-cores3-camera-hardware"], "tls": "nuttx",
                }
                expected["m5stack-cores3-camera"] = {
                    **expected["cores3-camera-qualification"],
                    **dict.fromkeys(("boot", "flash", "settings", "watchdog"), "nuttx"),
                }
                expected["cores3-camera-pil"] = expected["m5stack-cores3-camera"]
                expected["mps2-an521-camera-pil"] = {"camera": "mock"}
                expected["esp32s3-qemu-camera-pil"] = expected["mps2-an521-camera-pil"]
                expected["pico2w-camera-loopback"] = {"camera": "mock"}
                expected["pico2w-camera-pil"] = {
                    "camera": "mock",
                    **dict.fromkeys(("console", "execution", "settings", "tls", "wifi"), "nuttx"),
                }
                expected["pico2w-tracker-playback"] = dict.fromkeys(
                    ("imu", "gnss", "wifi", "ble", "tls", "console", "execution", "syslog"), "nuttx",
                )
                expected["cores3-retained-crash"] = {"imu": "none", "gnss": "none", "watchdog": "nuttx"}
                expected["mps2-an521-retained-crash"] = {"imu": "none", "gnss": "none"}
                expected["pico2w-retained-crash"] = {"watchdog": "nuttx"}
                expected["m5stack-cores3-blinky"] = {"led": "nuttx", "timer": "nuttx"}
                expected["wroom-blinky"] = {"led": "nuttx", "timer": "nuttx"}
                expected["wroom-timer-smp"] = expected["wroom-blinky"]
                # The Pico 2 W LED is on the CYW43439 radio, so native board
                # bring-up deliberately retains the Wi-Fi binding.
                expected["pico2w-blinky"] = {"led": "nuttx", "timer": "nuttx", "wifi": "nuttx"}
                expected["m5stack-cams3-5mp"] = {
                    **expected["esp32s3-camera-stream-startup"], "syslog": "nuttx",
                }
                expected["cams3-5mp-capture"] = expected["esp32s3-camera"]
                self.assertEqual(features, expected.get(profile_name,
                                 {"imu": "mock", "gnss": "mock"}))
                self.assertNotIn("hal-features", data)
                if not features and platform.is_relative_to(PLATFORMS):
                    self.assertFalse(data.get("requires-qemu", True), f"{platform} needs HAL selections")
                kconfig = data.get("kconfig", {})
                self.assertLessEqual(set(kconfig), {"values"})
                for table in kconfig.values():
                    self.assertIsInstance(table, dict)
                    self.assertTrue(all(isinstance(value, str) for value in table.values()))
                text = platform.read_text()
                for name in APP_OWNED:
                    self.assertNotIn(name, text, f"{platform} owns app policy {name}")

    def test_controller_uses_the_existing_same_pad_peripheral_profiles(self):
        cases = (
            ("wroom-pulse", "/dev/pwm0", "/dev/gpio2",
             ("ESP32S3_DEVKIT_GPIO_IRQ_PIN=14", "ESPRESSIF_LEDC_CHANNEL0_PIN=14",
              "ESPRESSIF_LEDC_GPIO_READBACK=y")),
            ("pico2w-pulse", "/dev/pwm7", "/dev/gpio14",
             ("RP23XX_PWM7A_GPIO=14", "RASPBERRYPI_PICO_2_GPIO_IRQ_RISING=y")),
        )
        for name, pwm, pin, native in cases:
            with self.subTest(profile=name):
                data = PLATFORM_CONFIG.resolve(name)
                self.assertEqual(data["hal"]["pulse"], "nuttx")
                self.assertEqual(data["pulse"], {"pwm": "pwm", "input": "gpio"})
                self.assertEqual(data["resources"]["pwm"]["device"], pwm)
                self.assertEqual(data["resources"]["gpio"]["device"], pin)
                self.assertEqual(data["resources"]["gpio"]["readback-of"], "pwm")
                self.assertEqual(data["hardware"]["signals"]["pwm"]["device"], pwm)
                self.assertEqual(data["hardware"]["signals"]["gpio"]["readback-of"], "pwm")
                self.assert_native(native_settings(data), *native, "DEV_GPIO_NPOLLWAITERS=1")
                output = PLATFORM_CONFIG.cargo_output(data, "pulse", "nuttx")
                self.assertIn(f"cargo:rustc-env=NXRS_PULSE_PWM_DEVICE={pwm}", output)
                self.assertIn(f"cargo:rustc-env=NXRS_PULSE_INPUT_DEVICE={pin}", output)
                self.assertFalse(any("NXRS_PULSE_STACK_BYTES" in line for line in output))

    def test_controller_uses_hardware_profiles_without_weakening_qualification_admission(self):
        manifest = "examples/pulse-controller/Cargo.toml"
        for profile in ("wroom-pulse", "pico2w-pulse", "esp32s3-qemu-pulse-mock"):
            with self.subTest(profile=profile):
                output = self.cargo_firmware("build", "--manifest-path", manifest,
                                             "--target", profile.replace("-", "_"), "--dry-run")
                self.assertEqual(json.loads(output.stdout)["command"], "controller")
        for profile, symbol in (("wroom-pulse", "ESP32S3_DEVKIT_GPIO_IRQ_PIN"),
                                ("pico2w-pulse", "RP23XX_PWM7A_GPIO")):
            with self.subTest(profile=profile, symbol=symbol):
                result = subprocess.run(
                    ["cargo", "+1.100.0", "firmware", "build", "--manifest-path", manifest,
                     "--target", profile.replace("-", "_"), "--kconfig-set", f"{symbol}=13", "--dry-run"],
                    cwd=ROOT, text=True, capture_output=True, timeout=60)
                self.assertNotEqual(result.returncode, 0)
                self.assertIn(f"Kconfig override for {symbol} conflicts with BSP resource requirement", result.stderr)
        for profile in ("esp32s3-peripherals", "pico2w-peripherals"):
            with self.subTest(profile=profile):
                result = subprocess.run(
                    ["cargo", "+1.100.0", "firmware", "build", "--manifest-path", manifest,
                     "--target", profile.replace("-", "_"), "--dry-run"], cwd=ROOT, text=True,
                    capture_output=True, timeout=60)
                self.assertNotEqual(result.returncode, 0)
                self.assertIn("qualification composition requires", result.stderr)

    def test_nrf5340_watch_combines_native_sensors_display_rtc_and_storage(self):
        data = PLATFORM_CONFIG.resolve("nrf5340-dk-smartwatch")
        self.assertEqual(data["hal"], dict.fromkeys(
            ("display", "imu", "ppg", "temperature", "battery", "flash", "settings"), "nuttx"))
        self.assert_native(native_settings(data), "NRF53_SYSTIMER_RTC=y",
                           "NRF53_SYSTIMER_SYSTICK=n", "NRF53_RTC0=y",
                           "NRF53_SPI2_MASTER=y", "NRF53_SPI3_MASTER=y",
                           "SPI_EXCHANGE=y", "SPI_CMDDATA=y",
                           "NRF53_I2C1_MASTER=y", "NRF53_I2C2_MASTER=n",
                           "NRF53_I2C3_MASTER=n", "NRF53_PWM0=n")
        graph = data["resolved-composition"]["graph"]
        self.assertEqual(graph["aliases"], {"display": "display", "imu": "imu", "ppg": "optical", "battery": "pmic", "temperature": "skin"})
        self.assertEqual(graph["resources"],
                         {"sensor_bus": {"kind": "i2c", "device": "/dev/i2c1", "frequency": 400000},
                          "optical_spi": {"kind": "spi", "device": "/dev/spi2", "frequency": 2000000}})
        self.assertEqual(data["hardware"]["hal"]["imu"]["devices"]["imu"]["implementation"], "Bmi270")
        self.assertEqual(data["hardware"]["hal"]["ppg"]["devices"]["optical"]["implementation"], "Max86141")
        self.assertEqual(graph["devices"]["optical"]["wake"], {"kind": "periodic"})
        self.assertEqual(graph["native_endpoints"]["display"]["device"], "/dev/lcd0")
        self.assertEqual(data["hardware"]["hal"]["battery"]["devices"]["pmic"]["implementation"], "Npm1300")
        self.assertEqual(graph["devices"]["pmic"]["bus"], "sensor_bus")
        self.assertEqual(data["hardware"]["hal"]["temperature"]["devices"]["skin"]["implementation"], "Max30208")
        self.assertEqual(graph["devices"]["skin"], {"bus": "sensor_bus", "address": 0x50,
                                                 "compatible": "adi,max30208"})
        self.assertEqual(data["flash"], {"device": "/dev/mtdqspi0"})
        # Both products explicitly use the same admitted onboard NOR layout.
        voice = PLATFORM_CONFIG.resolve("nrf5340-dk-voice-offline")
        self.assertEqual(voice["flash"], data["flash"])
        overlay = PLATFORMS / "nuttx/nrf53/nrf5340/profiles/qspi-storage.overlay.toml"
        self.assertIn(str(overlay), data["sources"])
        self.assertIn(str(overlay), voice["sources"])
        self.assert_native(native_settings(data), "NRF53_QSPI=y", "MTD_CONFIG_NVS=y",
                           "NRF5340_DK_QSPI_CONFIG_SIZE=8192", "FS_LITTLEFS=n")
        for fixture in ("nrf5340-dk-lcd", "nrf5340-dk-buttons"):
            profile = PLATFORM_CONFIG.resolve(fixture)
            self.assertNotIn("flash", profile["hal"])
            self.assertNotIn("settings", profile["hal"])
            self.assertNotIn("NRF53_QSPI", native_settings(profile))

    def test_nrf5340_connected_wearables_keep_product_resources(self):
        for offline, connected in (("smartwatch", "smartwatch-connected"),
                                   ("voice-offline", "voice-connected")):
            original = PLATFORM_CONFIG.resolve(f"nrf5340-dk-{offline}")
            radio = PLATFORM_CONFIG.resolve(f"nrf5340-dk-{connected}")
            self.assertEqual(radio["hal"], {**original["hal"], "ble": "nuttx", "tls": "nuttx"})
            self.assertEqual(radio["resolved-composition"]["graph"],
                             original["resolved-composition"]["graph"])
            self.assert_native(native_settings(radio), "RAM_SIZE=491520", "NRF53_NET_BOOT=y",
                               "NRF53_NET_POWER_ON_BOOT=n", "RPTUN=y", "BLUETOOTH_RPMSG=y", "NET_TCP=y", "PREALLOC_MQ_MSGS=32")

    def test_nrf5340_lcd_uses_dedicated_checked_spim3(self):
        data = PLATFORM_CONFIG.resolve("nrf5340-dk-lcd")
        self.assertEqual(data["display"], {"device": "/dev/lcd0", "interface": "lcddev"})
        self.assert_native(native_settings(data), "NRF53_SPI3_MASTER=y",
                           "NRF53_I2C3_MASTER=n", "NRF53_SPI_MASTER_INTERRUPTS=y",
                           "SPI_EXCHANGE=y", "SPI_CMDDATA=y",
                           "LCD_DEV=y", "LCD_NOGETRUN=y", "LCD_GC9A01=y",
                           "LCD_GC9A01_XRES=240", "LCD_GC9A01_YRES=240",
                           "LCD_GC9A01_FREQUENCY=8000000")
        self.assertNotIn("NRF53_SPI2_MASTER", native_settings(data))

    def test_nrf5340_imu_resource_is_interrupt_driven_i2c1(self):
        data = PLATFORM_CONFIG.resolve("nrf5340-dk-imu")
        self.assert_native(native_settings(data), "NRF53_I2C1_MASTER=y", "I2C_DRIVER=y",
                           "I2C_POLLED=n", "NRF53_UART1=n", "NRF53_SPI1_MASTER=n",
                           "BOARD_LATE_INITIALIZE=y", "NRF53_I2C_MASTER_COPY_BUF_SIZE=128")
        graph = data["resolved-composition"]["graph"]
        self.assertEqual(graph["resources"]["sensor_bus"],
                         {"kind": "i2c", "device": "/dev/i2c1", "frequency": 400000})
        self.assertEqual(graph["devices"]["imu"]["address"], 0x68)
        self.assertEqual(graph["devices"]["imu"]["wake"], {"kind": "periodic"})

    def test_nrf5340_spi_overlay_uses_checked_interrupt_controller(self):
        data = json.loads(self.cargo_firmware(
            "profile", "--platform", "nrf5340-dk-imu",
            "--manifest-path", "tests/nuttx-std/imu-qualification/Cargo.toml",
            "--overlay", "tests/nuttx-std/imu-qualification/overlays/nrf5340-dk-bmi270-spi.toml",
        ).stdout)
        settings = native_settings(data)
        self.assert_native(settings, "NRF53_SPI2_MASTER=y",
                           "NRF53_SPI_MASTER_INTERRUPTS=y", "SPI_EXCHANGE=y",
                           "SPI_DRIVER=y", "NRF53_SPI_MASTER_TIMEOUT_MS=10",
                           "NRF53_I2C2_MASTER=n", "NRF53_PWM0=n",
                           "BOARD_LATE_INITIALIZE=y")
        self.assertNotIn("NRF53_I2C1_MASTER", settings)
        self.assertNotIn("SPI_CMDDATA", settings)
        graph = data["resolved-composition"]["graph"]
        self.assertEqual(graph["resources"],
                         {"sensor_spi": {"kind": "spi", "device": "/dev/spi2",
                                         "frequency": 1000000}})
        self.assertEqual(graph["imu_implementation"], "Bmi270Spi")
        self.assertEqual(graph["aliases"], {"imu": "imu_spi"})
        self.assertEqual(graph["devices"]["imu_spi"]["chip-select"], 0)
        self.assertEqual(graph["devices"]["imu_spi"]["spi-mode"], 0)

    def test_cores3_sensor_resources_and_invalid_bindings(self):
        data = PLATFORM_CONFIG.resolve("m5stack-cores3-gnss")
        self.assert_native(native_settings(data), "USEC_PER_TICK=1000",
                           "UART1_BAUD=921600", "ESP32S3_RX_FIFO_THRD=64")
        graph = data["resolved-composition"]["graph"]
        self.assertEqual(graph["resources"]["receiver_uart"],
                         {"kind": "uart", "device": "/dev/ttyS1", "baud": 921600})
        self.assertEqual(graph["resources"]["sensor_bus"],
                         {"kind": "i2c", "device": "/dev/i2c0", "frequency": 400000})
        self.assertEqual(graph["devices"]["imu"]["address"], 0x68)
        self.assertEqual(graph["devices"]["imu"]["wake"], {"kind": "periodic"})
        self.assertNotIn("stack_bytes", graph)
        self.assertNotIn("gnss_stack_bytes", graph)
        for path, value in (
                (("resources", "receiver_uart", "baud"), True),
                (("resources", "receiver_uart", "device"), "/dev/../ttyS1"),
                (("devices", "imu", "address"), 0x70),
                (("resources", "sensor_bus", "frequency"), 0),
                (("devices", "imu", "wake"), {"kind": "interrupt", "resource": "missing"}),
                (("hal", "gnss"), "mock"),
                (("hal", "imu"), "mock")):
            with self.subTest(path=path, value=value):
                invalid = copy.deepcopy(data)
                record = invalid
                for key in path[:-1]:
                    record = record[key]
                record[path[-1]] = value
                with self.assertRaises(ValueError):
                    PLATFORM_CONFIG.composition_config(invalid)

    def test_cores3_tracker_defaults_match_combined_radio_replay(self):
        product = PLATFORM_CONFIG.resolve("m5stack-cores3-dual-imu")
        replay = PLATFORM_CONFIG.resolve("cores3-main-radio-replay")
        self.assertEqual(product["cpus"], 2)
        # Direct-init replay has different shell/network startup settings.
        # The radio, sensor and memory budgets must remain matched.
        startup = {"NSH_DISABLEBG", "NETUTILS_NETINIT"}
        self.assertEqual({k: v for k, v in native_settings(product).items() if k not in startup},
                         {k: v for k, v in native_settings(replay).items() if k not in startup})
        self.assertEqual(product["hal"], replay["hal"])
        for name, args in (("cores3-radio-rapid-replay", ["1000", "rapid-reconnects"]),
                           ("cores3-ble-progress-recovery", ["725", "ble-progress-recovery"])):
            qualification = PLATFORM_CONFIG.resolve(name)
            self.assertEqual(qualification["hal"], replay["hal"])
            self.assertEqual(qualification["kconfig"], replay["kconfig"])
            self.assertEqual(qualification["init"]["network"], "on-acquire")
            self.assertEqual(qualification["init"]["args"], args)
        self.assertEqual(product["devices"]["navigation"]["pps"], "gnss_pps")
        self.assertEqual(product["devices"]["navigation"]["navigation-period-ms"], 500)
        self.assert_native(native_settings(product),
                           "ESP32S3_SPIRAM_SPEED_40M=y", "ESP32S3_INSTRUCTION_CACHE_32KB=y",
                           "ESP32S3_INSTRUCTION_CACHE_LINE_32B=y", "ESP32S3_DATA_CACHE_64KB=y",
                           "ESP32S3_DATA_CACHE_LINE_32B=y", "ESPRESSIF_WIFI_BT_COEXIST=y", "ESPRESSIF_BLE=y")
        self.assertNotEqual(native_settings(product).get("BLUETOOTH_CNTRL_HOST_FLOW_DISABLE"), "y")
        self.assert_native(native_settings(product), "BOARD_CRASHDUMP_EARLY=y",
                           "BOARD_RESET_ON_ASSERT=2")

    def test_cores3_tracker_selects_distinct_devices_on_the_shared_bus(self):
        data = PLATFORM_CONFIG.resolve("m5stack-cores3-dual-imu")
        graph = data["resolved-composition"]["graph"]
        primary = graph["devices"][graph["aliases"]["imu"]]
        secondary = graph["devices"][graph["aliases"]["imu_secondary"]]
        self.assertEqual((primary["address"], secondary["address"]), (0x69, 0x68))
        self.assertEqual(primary["bus"], secondary["bus"])
        gauge = graph["devices"][graph["aliases"]["battery"]]
        self.assertEqual((gauge["bus"], gauge["address"]), ("sensor_bus", 0x34))
        for address in (0x35, 0x69):
            invalid = copy.deepcopy(data)
            invalid["devices"][graph["aliases"]["battery"]]["address"] = address
            with self.subTest(address=address), self.assertRaises(ValueError):
                PLATFORM_CONFIG.composition_config(invalid)
        self.assertEqual(graph["devices"][graph["aliases"]["gnss"]]["bus"], "receiver_uart")
        self.assertEqual(data["display"]["device"], "/dev/spi2")
        self.assertEqual(data["touch"]["device"], "/dev/input0")
        self.assert_native(native_settings(data), "MTD_CONFIG_NAMED=y")

    def test_nordic_recording_lab_selects_only_reserved_raw_storage(self):
        profile = PLATFORM_CONFIG.resolve("nrf5340-recording-lab")
        self.assertEqual(profile["flash"]["device"], "/dev/nxrs-recording-lab")
        self.assertEqual(profile["composition"]["mode"], "qualification")
        self.assert_native(native_settings(profile), "FS_LITTLEFS=n", "NRF53_QSPI=y",
                           "MTD_MX25RXX=y", "MTD_PARTITION=y", "BCH=y",
                           "BCH_BUFFER_ALIGNMENT=4", "MX25RXX_SECTOR512=n",
                           "MX25RXX_PAGE128=n")

    def test_battery_binding_can_select_npm1300_without_changing_the_bus(self):
        data = PLATFORM_CONFIG.resolve("m5stack-cores3-dual-imu")
        graph = data["resolved-composition"]["graph"]
        gauge = data["devices"][graph["aliases"]["battery"]]
        gauge.update(compatible="nordic,npm1300", address=0x6b)
        resolved = PLATFORM_CONFIG.composition_config(data)
        selected = resolved["graph"]["devices"][graph["aliases"]["battery"]]
        self.assertEqual((selected["bus"], selected["address"]), ("sensor_bus", 0x6b))
        gauge["address"] = 0x34
        with self.assertRaises(ValueError):
            PLATFORM_CONFIG.composition_config(data)

    def test_camera_profiles_share_smp_budget_and_keep_a_single_core_control(self):
        signed = PLATFORM_CONFIG.resolve('esp32s3-camera-stream-startup')
        unsigned = PLATFORM_CONFIG.resolve('esp32s3-camera-stream')
        maintenance = PLATFORM_CONFIG.resolve('esp32s3-camera-stream-ssh')
        control = PLATFORM_CONFIG.resolve('esp32s3-camera-stream-single-core')
        self.assertEqual(signed['cpus'], unsigned['cpus'])
        self.assertEqual(signed['detector'], unsigned['detector'])
        self.assertEqual(signed['detector']['sample-ms'], 500)
        self.assertEqual(signed['detector']['compute-core'], 1)
        self.assertEqual(maintenance['cpus'], signed['cpus'])
        self.assertEqual(maintenance['detector']['compute-core'], signed['detector']['compute-core'])
        for profile in (signed, unsigned, maintenance):
            self.assertEqual(profile['cpus'], 2)
            config = native_settings(profile)
            self.assert_native(config, 'ESP32S3_SYSTIMER_CLOCK=y', 'ESP32S3_TICKLESS=n',
                               'NET_TCP_WRITE_BUFFERS=y', 'NET_SEND_BUFSIZE=16384',
                               'NET_MAX_SEND_BUFSIZE=16384', 'NET_TCP_NWRBCHAINS=16',
                               'NET_TCP_ALLOC_WRBCHAINS=0')
            for counter in ('ARCH_PERF_EVENTS', 'PERF_OVERFLOW_CORRECTION'):
                self.assertNotEqual(config.get(counter), 'y')
        self.assertEqual(control['cpus'], 1)
        self.assertNotIn('compute-core', control['detector'])
        for profile in (signed, maintenance, PLATFORM_CONFIG.resolve('m5stack-cores3-camera')):
            self.assert_native(native_settings(profile), 'BOARD_CRASHDUMP_EARLY=y',
                               'BOARD_RESET_ON_ASSERT=2')

    def test_cargo_frontend_help_is_successful(self):
        output = self.cargo_firmware("--help").stdout
        self.assertIn("cargo nxrs build <app-target>", output)

    def test_radio_profiles_keep_both_transports_and_station_requirements(self):
        for board in ("esp32s3", "pico2w"):
            with self.subTest(board=board):
                config = native_settings(PLATFORM_CONFIG.resolve(f'{board}-radio'))
                for feature in ('NET_IPv4', 'NET_UDP', 'NET_BROADCAST',
                                'WIRELESS_BLUETOOTH_HOST', 'NET_BLUETOOTH', 'NETUTILS_DHCPC'):
                    self.assert_native(config, 'CONFIG_' + feature + '=y')
                for setting in ('BLUETOOTH_MAX_CONN=1', 'PREALLOC_MQ_MSGS=32'):
                    self.assert_native(config, setting)
                self.assertNotEqual(config.get('IEEE80211_BROADCOM_FRAME_TRACE'), "y")
        esp_profile = PLATFORM_CONFIG.resolve('esp32s3-radio')
        self.assertEqual(esp_profile['image'], 'nuttx.bin')
        self.assertFalse(esp_profile['requires-qemu'])
        esp = native_settings(esp_profile)
        self.assertEqual(esp.get('ESP32S3_QEMU_IMAGE'), "n")
        self.assert_native(esp, 'CONFIG_ESP_COEX_SW_COEXIST_ENABLE=y')
        self.assert_native(esp, 'CONFIG_ESPRESSIF_WIFI_BT_COEXIST=y')
        self.assert_native(esp, 'BOARD_INITTHREAD_STACKSIZE=8192')

    def test_wifi_scan_profile_has_driver_resources_but_no_boot_credentials(self):
        data = PLATFORM_CONFIG.resolve('esp32s3-wifi')
        config = native_settings(data)
        for feature in ('SCHED_LPWORK', 'PTHREAD_MUTEX_TYPES', 'SYSLOG_CONSOLE',
                        'DRIVERS_WIRELESS', 'DRIVERS_IEEE80211',
                        'NETDEV_WIRELESS_IOCTL', 'NETDEV_WIRELESS_HANDLER',
                        'NETDEV_LATEINIT', 'TIMER'):
            self.assertEqual(config.get(feature), "y")
        for setting in ('TLS_TASK_NELEM=1', 'SCHED_LPWORKSTACKSIZE=4096',
                        'ESPRESSIF_WIFI_SCAN_RESULT_SIZE=4096',
                        'IOB_NBUFFERS=100', 'IOB_BUFSIZE=400', 'NET_ETH_PKTSIZE=1514'):
            self.assert_native(config, setting)
        for feature in ('WIRELESS_WAPI', 'NETINIT_DHCPC', 'ESPRESSIF_BLE'):
            self.assertEqual(config.get(feature), "n")
        self.assertEqual(config.get('NETUTILS_DHCPC'), "y")
        self.assertEqual(config.get('NETDB_DNSCLIENT'), "y")
        self.assert_native(config, 'CONFIG_NET_BINDTODEVICE=y')
        self.assertEqual(config.get('SERIAL_TERMIOS'), "y")
        for setting in ('ARP_SEND_DELAYMSEC=200', 'ARP_SEND_MAXTRIES=5'):
            self.assert_native(config, setting)
        for feature in ('DEBUG_WIRELESS_INFO', 'DEBUG_NET_INFO'):
            self.assertEqual(config.get(feature), "n")
        self.assertFalse(any('SSID' in value or 'PASSPHRASE' in value
                             for value in config))

    def test_camera_profile_selects_standard_capture_and_freenove_wiring(self):
        data = PLATFORM_CONFIG.resolve('esp32s3-camera')
        self.assertEqual(data['hal'], {'camera': 'nuttx'})
        self.assertEqual(data['image'], 'nuttx.bin')
        config = native_settings(data)
        for feature in ('ESP32S3_CAM', 'VIDEO_STREAM', 'VIDEO_OV3660',
                        'ESP32S3_I2C0', 'ESP32S3_DEVKIT_FREENOVE_CAMERA'):
            self.assertEqual(config.get(feature), "y")
        for pin, value in {'XCLK': 15, 'PCLK': 13, 'VSYNC': 6, 'HREF': 7,
                           'D0': 11, 'D1': 9, 'D2': 8, 'D3': 10,
                           'D4': 12, 'D5': 18, 'D6': 17, 'D7': 16}.items():
            self.assert_native(config, f'ESP32S3_CAM_{pin}_PIN={value}')
        self.assert_native(config, 'ESP32S3_I2C0_SDAPIN=4')
        self.assert_native(config, 'ESP32S3_I2C0_SCLPIN=5')
        self.assert_native(config, 'ESP32S3_CAM_XCLK_FREQUENCY=16000000')
        # PSRAM must actually back malloc; DMA descriptors remain kernel/internal.
        for feature in ('ESP32S3_SPIRAM_USER_HEAP', 'MM_KERNEL_HEAP', 'SCHED_LPWORK'):
            self.assert_native(config, 'CONFIG_' + feature + '=y')

    def test_cams3_capture_and_product_share_sensor_wiring(self):
        capture = PLATFORM_CONFIG.resolve("cams3-5mp-capture")
        product = PLATFORM_CONFIG.resolve("m5stack-cams3-5mp")
        capture_config = native_settings(capture)
        product_config = native_settings(product)
        for key, value in capture_config.items():
            if key.startswith(("ESP32S3_CAM_", "ESP32S3_I2C0_", "ESP32S3_DEVKIT_RUST_CAMERA_SENSOR", "ESP32S3_DEVKIT_CAMERA_RESET_PIN")):
                self.assertEqual(product_config.get(key), value)
        for config in (capture_config, product_config):
            self.assert_native(config, "ESP32S3_DEVKIT_RUST_CAMERA_SENSOR=y")
            self.assert_native(config, "ESP32S3_CAM_VSYNC_PIN=42")
            self.assert_native(config, "ESP32S3_CAM_VSYNC_FRAME_HIGH=y")
            self.assert_native(config, "ESP32S3_CAM_HREF_PIN=18")
            self.assertNotEqual(config.get("VIDEO_OV3660"), "y")
            self.assertNotEqual(config.get("ESP32S3_DEVKIT_FREENOVE_CAMERA"), "y")
        self.assertEqual(capture["camera"]["sensor"], "mega,py260")
        self.assertEqual(product["camera"]["sensor"], capture["camera"]["sensor"])
        self.assertNotIn("boot", capture["hal"])
        self.assertEqual(product["hal"]["boot"], "nuttx")
        self.assertEqual(product["hal"]["syslog"], "nuttx")
        for setting in ("RAMLOG_SYSLOG=y", "RAMLOG_NONBLOCKING=y", "RAMLOG_BUFSIZE=4104",
                        "SYSLOG_CONSOLE=n", "SYSLOG_MAX_CHANNELS=1"):
            self.assert_native(product_config, setting)

    def test_stream_profile_preserves_camera_wiring_and_enables_only_station_radio(self):
        base = PLATFORM_CONFIG.resolve('esp32s3-camera')
        data = tomllib.loads((WROOM / 'esp32s3-camera-stream.toml').read_text())
        self.assertEqual(data['extends'], 'esp32s3-camera')
        self.assertEqual(data['hal'], {'wifi': 'nuttx', 'detector': 'nuttx',
                                       'console': 'nuttx', 'execution': 'nuttx'})
        self.assertEqual(data['console'], {'device': '/dev/ttyACM0'})
        self.assertEqual(data['scheduling'], {'background': 80, 'normal': 90})
        config = native_settings(PLATFORM_CONFIG.resolve('esp32s3-camera-stream'))
        for key, value in native_settings(base).items():
            if key.startswith(('ESP32S3_CAM_', 'ESP32S3_I2C0_')):
                self.assertEqual(config.get(key), value)
        for feature in ('ESP32S3_CAM', 'VIDEO_OV3660', 'ESPRESSIF_WIFI',
                        'ESPRESSIF_WIFI_STATION', 'NET_TCP', 'NET_UDP',
                        'ESP32S3_SPIRAM_USER_HEAP', 'SCHED_CRITMONITOR',
                        'ESP32S3_INSTRUCTION_CACHE_32KB', 'NET_TCP_SELECTIVE_ACK',
                        'ESP32S3_SPIRAM_SPEED_80M', 'ESP32S3_DATA_CACHE_64KB',
                        'ESP32S3_DATA_CACHE_LINE_64B', 'ESP32S3_SPIRAM_MEMTEST',
                        'NET_TCP_OUT_OF_ORDER'):
            self.assertEqual(config.get(feature), "y")
        for feature in ('ESPRESSIF_BLE', 'NETINIT_DHCPC', 'ESP32S3_QEMU_IMAGE'):
            self.assertEqual(config.get(feature), "n")
        self.assertFalse(any('SSID' in value or 'PASSPHRASE' in value for value in config))
        for setting in ('ESP32S3_CAM_XCLK_DRIVE_STRENGTH=0',
                        'NET_TCP_PREALLOC_CONNS=16', 'NET_TCP_ALLOC_CONNS=0',
                        'NET_PREALLOC_DEVIF_CALLBACKS=64', 'NET_ALLOC_DEVIF_CALLBACKS=0',
                        'NET_TCP_OUT_OF_ORDER_BUFSIZE=4096'):
            self.assert_native(config, setting)
        maintenance = PLATFORM_CONFIG.resolve('esp32s3-camera-stream-ssh')
        self.assertEqual(native_settings(maintenance).get('NET_TCP_WRITE_BUFFERS'), 'y')

    def test_cargo_frontend_lists_apps_and_platforms(self):
        apps = self.cargo_firmware("--list-apps").stdout.splitlines()
        self.assertEqual(apps, sorted(FIRMWARE_APPS))

        platforms = self.cargo_firmware("--list-platforms").stdout.splitlines()
        self.assertEqual(platforms, ["cams3", "cores3", "linux", "macos", "nrf52840", "nrf5340", "pico2w", "web", "windows", "wroom"])
        self.assertEqual(sorted(path.parent.name for path in PLATFORMS.glob("**/profile.toml")), platforms)

    def test_pico_radio_profile_excludes_gpio25_led_and_boot_credentials(self):
        data = PLATFORM_CONFIG.resolve("pico2w-wifi")
        self.assertEqual(data["radio-firmware"], "cyw43439")
        self.assertFalse(data["requires-qemu"])
        config = native_settings(data)
        for disabled in ("ARCH_LEDS", "USERLED", "NETINIT_DHCPC", "WIRELESS_WAPI",
                         "DEBUG_WIRELESS_INFO", "DEBUG_NET_INFO"):
            self.assertEqual(config.get(disabled), "n")
        self.assertEqual(config.get("RP23XX_INFINEON_CYW43439"), "y")
        self.assertEqual(config.get("NETDB_DNSCLIENT"), "y")
        for feature in ("SYSLOG_CDCACM", "DEBUG_WIRELESS_ERROR"):
            self.assertEqual(config.get(feature), "y")
        # DEV_CONSOLE activates physical UART init on this pinned ARM port.
        self.assertEqual(config.get("DEV_CONSOLE"), "n")
        self.assertEqual(config.get("SYSLOG_CONSOLE"), "n")
        self.assertFalse(any("SSID" in setting or "PASSPHRASE" in setting or
                             "FIRMWARE_BIN_PATH" in setting for setting in config))

    def test_usb_bootloader_trigger_is_limited_to_pico_development(self):
        for name, _ in firmware_profiles():
            config = native_settings(PLATFORM_CONFIG.resolve(name))
            enabled = name in ("pico2w-wifi", "pico2w-ble", "pico2w-radio", "pico2w-mpsc",
                               "pico2w-std-qualification", "pico2w-peripherals", "pico2w-pulse",
                               "pico2w-camera-loopback", "pico2w-camera-pil", "pico2w-tracker-playback",
                               "pico2w-retained-crash", "pico2w-blinky")
            self.assertEqual(config.get("CDCACM_1200BPS_BOOTLOADER") == "y", enabled, name)

    def test_radio_profiles_omit_retired_instrumentation_and_keep_bounded_logs(self):
        for platform in ("pico2w-radio", "esp32s3-radio"):
            config = native_settings(PLATFORM_CONFIG.resolve(platform))
            for symbol in ("NET_STATISTICS", "NETDEV_STATISTICS",
                           "IEEE80211_BROADCOM_FRAME_TRACE"):
                self.assertNotEqual(config.get(symbol), "y")
            self.assertFalse(any("DUMPPACKET" in symbol for symbol, value in config.items() if value == "y"))
            if platform == "pico2w-radio":
                self.assertEqual(config.get("DEBUG_WIRELESS_WARN"), "y")
                for symbol in ("RAMLOG", "RAMLOG_SYSLOG", "RAMLOG_NONBLOCKING"):
                    self.assertEqual(config.get(symbol), "y")
                self.assert_native(config, "CONFIG_RAMLOG_BUFSIZE=4096")
                self.assertEqual(config.get("SYSLOG_CDCACM"), "n")

    def test_coexistence_fixture_uses_the_product_psram_budget(self):
        upload = native_settings(PLATFORM_CONFIG.resolve("esp32s3-qemu-tracker-upload"))
        self.assertNotEqual(upload.get("ESP32S3_SPIRAM"), "y")
        for profile in ("esp32s3-qemu-tracker-coexist", "esp32s3-qemu-tracker-smp",
                        "esp32s3-qemu-tracker-diagnostics"):
            with self.subTest(profile=profile):
                config = native_settings(PLATFORM_CONFIG.resolve(profile))
                for setting in ("ESP32S3_SPIRAM", "ESP32S3_SPIRAM_USER_HEAP"):
                    self.assertEqual(config.get(setting), "y")
                self.assertEqual(config.get("ESP32S3_SPIRAM_TYPE_ESPPSRAM64"), "y")
                self.assertEqual(config.get("ESP32S3_SPIRAM_COMMON_HEAP"), "n")

    def test_tracker_profiles_route_system_logs_to_bounded_ram_only(self):
        for profile in ("m5stack-cores3-dual-imu", "m5stack-cores3-stamp-catm",
                        "cores3-tracker-diagnostics", "esp32s3-qemu-tracker-ram-syslog",
                        "esp32s3-qemu-tracker-persistent"):
            with self.subTest(profile=profile):
                data = PLATFORM_CONFIG.resolve(profile)
                self.assertEqual(data["hal"]["syslog"], "nuttx")
                self.assertEqual(data["console"]["device"], "/dev/console")
                config = native_settings(data)
                self.assert_native(config, "SYSLOG_BUFFER=y")
                self.assert_native(config, "SYSLOG_BUFSIZE=384")
                if profile == "esp32s3-qemu-tracker-ram-syslog":
                    upload = native_settings(PLATFORM_CONFIG.resolve("esp32s3-qemu-tracker-upload"))
                    self.assertEqual({k: config[k] for k in upload}, upload)
                    for name, value in {"SYSLOG": "y", "RAMLOG_SYSLOG": "y",
                                        "RAMLOG_NONBLOCKING": "y", "RAMLOG_BUFSIZE": "4104",
                                        "SYSLOG_MAX_CHANNELS": "1", "SYSLOG_DEVPATH": '"/dev/kmsg"',
                                        "SYSLOG_CONSOLE": "n", "SYSLOG_DEFAULT": "n"}.items():
                        self.assertEqual(config[name], value)
                    continue
                for name in ("SYSLOG", "RAMLOG", "RAMLOG_SYSLOG", "RAMLOG_NONBLOCKING"):
                    self.assertEqual(config.get(name), "y")
                for setting in ("RAMLOG_BUFSIZE=4104", "SYSLOG_MAX_CHANNELS=1",
                                'SYSLOG_DEVPATH="/dev/kmsg"'):
                    self.assert_native(config, setting)
                for name in ("SYSLOG_CONSOLE", "SYSLOG_DEFAULT", "SYSLOG_CHAR",
                             "SYSLOG_STREAM", "SYSLOG_RPMSG", "SYSLOG_RTT", "SYSLOG_CDCACM",
                             "SYSLOG_REGISTER", "SYSLOG_IOCTL", "SYSLOG_INTBUFFER", "CONSOLE_SYSLOG"):
                    self.assertEqual(config.get(name), "n")

    def test_station_profiles_accept_the_broadcast_dhcp_replies_they_request(self):
        for platform in ("esp32s3-wifi", "pico2w-wifi"):
            with self.subTest(platform=platform):
                config = native_settings(PLATFORM_CONFIG.resolve(platform))
                self.assert_native(config, "NETUTILS_DHCPC_BOOTP_FLAGS=0x8000")
                self.assertEqual(config.get("NET_BROADCAST"), "y")
                for setting in ("ARP_SEND_DELAYMSEC=200", "ARP_SEND_MAXTRIES=5"):
                    self.assert_native(config, setting)

    def test_cargo_frontend_resolves_app_and_profile_without_a_shell_backend(self):
        profiles = {
            "home-cam": "esp32s3-camera-stream-startup",
            "motion-tracker": "m5stack-cores3-dual-imu",
            "smartwatch": "nrf5340",
            "voice-wearable": "nuttx-sim-voice",
        }
        # The ordinary command has a low-level SIM device fixture. The
        # incomplete physical board must still fail capability admission.
        with self.assertRaises(subprocess.CalledProcessError) as failure:
            self.cargo_firmware("build", "voice_wearable-nrf5340_dk", "--dry-run")
        self.assertIn("missing required capability", failure.exception.stderr)
        for app, (package, binary, command, stack) in FIRMWARE_APPS.items():
            output = json.loads(self.cargo_firmware(
                "build", app.replace("-", "_") + "-" + profiles.get(app, "pico2-mock").replace("-", "_"), "--dry-run",
            ).stdout)
            self.assertEqual(output["deployment"]["app_package"],package)
            self.assertEqual(output["bin"],binary)
            self.assertEqual(output["command"],command)
            self.assertEqual(output["backend"],"nuttx")
            entry = output["deployment"]["resource-budgets"]["registered-command"]
            self.assertEqual(entry["priority"], 100)
            self.assertEqual(entry["stack-bytes"], stack)
        watch = json.loads(self.cargo_firmware("build", "smartwatch-nrf5340", "--dry-run").stdout)
        explicit = json.loads(self.cargo_firmware(
            "build", "--app", "smartwatch", "--profile", "nrf5340-dk-smartwatch", "--dry-run",
        ).stdout)
        self.assertEqual(watch["deployment"], explicit["deployment"])
        self.assertEqual(watch["deployment"]["platform"], "nrf5340-dk-smartwatch")
        for target in ("freenove_wroom","cores3","pico2w","nrf5340","nrf52840"):
            output=json.loads(self.cargo_firmware("build", "std_demo-" + target, "--dry-run").stdout)
            self.assertEqual(output["backend"],"nuttx")
        fixture = json.loads(self.cargo_firmware(
            "build", "--manifest-path", "tests/microduck-pil/Cargo.toml",
            "--target", "m5stack_cores3_microduck",
            "--overlay", "tests/profiles/microduck-pil.overlay.toml", "--dry-run",
        ).stdout)
        self.assertEqual(fixture["deployment"]["app_package"], "nxrs-microduck-pil")
        self.assertEqual(fixture["command"], "microduck_pil")

    def test_default_cores3_tracker_starts_directly_and_shell_build_remains_available(self):
        def budgets(target):
            result = json.loads(self.cargo_firmware("build", target, "--dry-run").stdout)
            return result["deployment"]["resource-budgets"]

        default = budgets("motion_tracker-cores3")
        entry = default["startup-entry"]
        self.assertEqual(entry["entrypoint"], "motion_tracker_main")
        for field in ("priority", "stack-bytes"):
            self.assertEqual(entry[field], default["registered-command"][field])
        shell = budgets("motion_tracker-m5stack_cores3_dual_imu")
        self.assertNotIn("startup-entry", shell)
        self.assertNotIn("startup-entry", budgets("dual_imu_demo-cores3"))

    def test_invalid_app_or_platform_is_rejected_before_backend(self):
        for args in [
            ("--app", "../event-demo", "--platform", "pico2-mock"),
            ("--app", "event-demo", "--platform", "../pico2"),
            ("--app", "missing", "--platform", "pico2w"),
        ]:
            with self.subTest(args=args):
                result = subprocess.run(
                    ["cargo", "+1.100.0", "firmware", *args, "--dry-run"],
                    cwd=ROOT,
                    check=False,
                    capture_output=True,
                    text=True,
                    timeout=60,
                )
                self.assertNotEqual(result.returncode, 0)


if __name__ == "__main__":
    unittest.main()
