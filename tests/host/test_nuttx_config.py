"""Focused tests for the pinned native configuration model and build CLI."""
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import unittest

ROOT = Path(__file__).resolve().parents[2]
FIXTURE = ROOT / "tests/host/fixtures/kconfig/Kconfig"
ADAPTER = ROOT / "tools/build/nuttx/kconfig.py"


class NativeModelTest(unittest.TestCase):
    def resolve(self, seed, requests, cli=(), fragment_order=None, requirements=None, board=None):
        with tempfile.TemporaryDirectory() as name:
            stage = Path(name)
            shutil.copyfile(FIXTURE, stage / "Kconfig")
            (stage / ".config").write_text(seed)
            query = {
                "catalog": True,
                "requirements": requirements or {},
                "requests": {name: [{"value": value, "source": "fixture:1",
                                    "command_line": name in cli,
                                    "fragment_order": (fragment_order or {}).get(name, 1)}]
                             for name, value in requests.items()},
            }
            if board:
                board_seed, defaults = board
                board_config = stage / "board.config"
                board_config.write_text(board_seed)
                query["board"] = {"config": str(board_config), "requests": {
                    name: [{"source": "defconfig:1", "value": value}]
                    for name, value in defaults.items()
                }}
            (stage / "requests.json").write_text(json.dumps(query))
            subprocess.run([sys.executable, ADAPTER], cwd=stage, check=True, capture_output=True,
                           env={**os.environ, "NXRS_KCONFIG_REPORT": str(stage / "report.json"),
                                "NXRS_KCONFIG_REQUESTS": str(stage / "requests.json")})
            return json.loads((stage / "report.json").read_text()), (stage / ".config").read_text()

    def test_board_defaults_are_checked_before_product_overrides(self):
        board = ("CONFIG_GATE=y\nCONFIG_ALT=y\nCONFIG_BUFFER=3\nCONFIG_LOCAL=y\n",
                 {"GATE": "y", "BUFFER": "3", "LOCAL": "y"})
        # Turning the peripheral off makes its buffer and choice unavailable.
        report, _ = self.resolve("", {"GATE": "n"}, board=board)
        self.assertEqual(report["problems"], [])
        self.assertEqual(report["symbols"]["GATE"]["effective"], "n")
        self.assertEqual(report["symbols"]["GATE"]["provenance"], [
            {"kind": "board default", "source": "defconfig:1", "value": "y"}])

        # The normalized board config no longer contains the typo or the
        # disabled choice. Invalid authored values must still be diagnosed.
        report, _ = self.resolve("", {}, board=(board[0], {
            "NONEXISTENT": "n", "BUFFER": "9", "ADDRESS": '"bad"', "SERIAL": "y",
        }))
        problems = "\n".join(report["problems"])
        self.assertIn("defconfig:1: CONFIG_NONEXISTENT requested 'n'; unknown symbol", problems)
        self.assertIn("CONFIG_BUFFER requested '9'; effective '3'", problems)
        self.assertIn("CONFIG_ADDRESS requested '\"bad\"'; invalid hex value", problems)
        self.assertIn("CONFIG_SERIAL requested 'y'; effective 'n'", problems)

        report, _ = self.resolve("", {"GATE": "n"}, board=(
            "CONFIG_GATE=y\nCONFIG_FEATURE=y\n# CONFIG_ALT is not set\n",
            {"GATE": "y", "FEATURE": "y", "ALT": "n"},
        ))
        self.assertTrue(any("defconfig:" in problem and "being y-selected" in problem
                            for problem in report["problems"]))

    def test_assertions_check_types_and_effective_values_without_assigning(self):
        report, native = self.resolve("", {}, requirements={"ADDRESS": "0x010", "SELECTED": "n"})
        self.assertFalse(report["problems"])
        report, changed = self.resolve("", {}, requirements={
            "ADDRESS": "0x11", "NONEXISTENT": "n", "LIMIT": '"bad"',
        })
        self.assertEqual(changed, native)
        self.assertIn("kconfig.require.ADDRESS: expected '0x11', effective '0x10'", report["problems"])
        self.assertIn("kconfig.require.NONEXISTENT: unknown symbol", report["problems"])
        self.assertIn("kconfig.require.LIMIT: invalid int value", report["problems"])

    def test_conditions_choices_and_reverse_dependencies(self):
        report, native = self.resolve(
            "CONFIG_GATE=y\nCONFIG_FEATURE=y\nCONFIG_ALT=y\nCONFIG_SERIAL=y\n"
            "# CONFIG_IMPLIED is not set\nCONFIG_BUFFER=03\n",
            {"BUFFER": "03", "IMPLIED": "n", "SERIAL": "y"},
        )
        self.assertFalse(report["problems"])
        symbols = report["symbols"]
        feature = symbols["FEATURE"]
        self.assertEqual(feature["locations"][0]["menu"], ["Inherited menu"])
        for part in ("CONFIG_GATE", "!CONFIG_BLOCKED", "CONFIG_LIMIT >= 4 || CONFIG_ALT"):
            self.assertIn(part, feature["requires"]["expression"])
        self.assertEqual(symbols["SELECTED"]["visibility"], "n")
        self.assertEqual(symbols["SELECTED"]["effective"], "y")
        self.assertEqual(symbols["SELECTED"]["enabled_by"][0]["symbol"], "FEATURE")
        self.assertIn("CONFIG_SELECTED=y\n", native)
        self.assertEqual(symbols["IMPLIED"]["implied_by"][0]["symbol"], "FEATURE")
        self.assertEqual(symbols["IMPLIED"]["effective"], "n")
        self.assertEqual(symbols["BUFFER"]["ranges"][0]["when"]["value"], "y")
        self.assertEqual(symbols["BUFFER"]["defaults"][0]["when"]["value"], "y")
        self.assertEqual(symbols["SERIAL"]["choice"]["selected"], "SERIAL")
        self.assertEqual(len(symbols["OTHERWISE"]["locations"]), 2)
        self.assertIn("||", symbols["OTHERWISE"]["requires"]["expression"])

    def test_known_disabled_unknown_disabled_and_clamped_values(self):
        report, native = self.resolve("CONFIG_FEATURE=y\n", {
            "NONEXISTENT": "n", "FEATURE": "y", "SELECTED": "n", "LIMIT": '"bad"',
        })
        self.assertNotIn("CONFIG_SELECTED", native)
        problems = "\n".join(report["problems"])
        self.assertIn("CONFIG_NONEXISTENT requested 'n'; unknown symbol", problems)
        self.assertIn("CONFIG_FEATURE requested 'y'; effective 'n'; requires", problems)
        self.assertIn("CONFIG_LIMIT requested '\"bad\"'; invalid int value", problems)
        self.assertNotIn("CONFIG_SELECTED requested", problems)

        report, _ = self.resolve("CONFIG_GATE=y\nCONFIG_FEATURE=y\nCONFIG_BUFFER=9\n",
                                 {"BUFFER": "9"})
        problems = "\n".join(report["problems"])
        self.assertIn("being y-selected", problems)
        self.assertIn("active range 1–4", problems)

    def test_later_layers_can_replace_a_choice_and_same_layer_conflicts_fail(self):
        seed = "CONFIG_GATE=y\nCONFIG_LOCAL=y\nCONFIG_SERIAL=y\n"
        requests = {"LOCAL": "y", "SERIAL": "y"}
        for layer in ({"cli": ("SERIAL",)}, {"fragment_order": {"SERIAL": 2}}):
            with self.subTest(layer=layer):
                report, _ = self.resolve(seed, requests, **layer)
                self.assertEqual(report["symbols"]["LOCAL"]["choice"]["selected"], "SERIAL")
                self.assertFalse(report["problems"])
        report, _ = self.resolve(seed, requests)
        self.assertTrue(any("CONFIG_LOCAL requested" in problem for problem in report["problems"]))

    def test_prompt_only_conditions_have_navigable_prerequisites(self):
        report, _ = self.resolve("", {})
        setting = report["symbols"]["PROMPT_ONLY"]
        self.assertEqual(setting["requires"], {"expression": "y", "value": "y"})
        self.assertEqual(setting["visibility"], "n")
        self.assertEqual(setting["prerequisites"], ["PROMPT_GATE"])
        self.assertEqual(setting["locations"][0]["prompt_condition"],
                         {"expression": "CONFIG_PROMPT_GATE", "value": "n"})

        report, _ = self.resolve("CONFIG_PROMPT_GATE=y\n", {})
        setting = report["symbols"]["PROMPT_ONLY"]
        self.assertEqual(setting["requires"], {"expression": "y", "value": "y"})
        self.assertEqual(setting["visibility"], "y")
        self.assertEqual(setting["prerequisites"], ["PROMPT_GATE"])


    def test_live_deltas_match_a_fresh_native_resolution_after_each_edit(self):
        edits = [
            {"GATE": "y", "FEATURE": "y", "LOCAL": "y", "PROMPT_GATE": "y", "BUFFER": "4"},
            {"GATE": "y", "FEATURE": "y", "LOCAL": "y", "BUFFER": "4"},
            {"GATE": "y", "FEATURE": "y", "SERIAL": "y", "BUFFER": "9"},
            {"ALT": "y", "LIMIT": "2", "NONEXISTENT": "n"},
            {},
            {},
        ]
        with tempfile.TemporaryDirectory() as name:
            stage = Path(name)
            shutil.copyfile(FIXTURE, stage / "Kconfig")
            query = stage / "requests.json"
            report = stage / "report.json"
            catalog = {}
            board_seed = "CONFIG_GATE=y\nCONFIG_ALT=y\nCONFIG_BUFFER=3\nCONFIG_LOCAL=y\n"
            defaults = {"BUFFER": "3", "GATE": "y"}
            board_config = stage / "board.config"
            board_config.write_text(board_seed)
            board = {"config": str(board_config), "requests": {
                name: [{"source": "defconfig:1", "value": value}]
                for name, value in defaults.items()
            }}
            with subprocess.Popen(
                [sys.executable, ADAPTER, "--live"], cwd=stage, stdin=subprocess.PIPE,
                stdout=subprocess.PIPE, text=True,
                env={**os.environ, "NXRS_KCONFIG_REPORT": str(report),
                     "NXRS_KCONFIG_REQUESTS": str(query)},
            ) as worker:
                for requests in edits:
                    requirements = {"ADDRESS": "0x010", "FEATURE": "n"}
                    seed = "".join(f"CONFIG_{key}={value}\n" for key, value in requests.items())
                    (stage / ".config").write_text(seed)
                    query.write_text(json.dumps({"requirements": requirements, "board": board, "requests": {
                        key: [{"source": "fixture:1", "value": value, "fragment_order": 1}]
                        for key, value in requests.items()
                    }}))
                    worker.stdin.write("\n")
                    worker.stdin.flush()
                    self.assertEqual(worker.stdout.readline().strip(), "nxrs-kconfig-report")
                    resolved = json.loads(report.read_text())
                    catalog.update(resolved["symbols"])
                    expected, config = self.resolve(seed, requests, requirements=requirements,
                                                    board=(board_seed, defaults))
                    self.assertEqual(catalog, expected["symbols"])
                    self.assertEqual(resolved["problems"], expected["problems"])
                    self.assertEqual((stage / ".config").read_text(), config)
                self.assertEqual(resolved["symbols"], {})
                worker.stdin.close()
                self.assertEqual(worker.wait(timeout=5), 0)


class CoreS3Test(unittest.TestCase):
    @unittest.skipUnless(os.getenv("NXRS_CONFIG_CLI"), "set NXRS_CONFIG_CLI to the built CLI")
    def test_real_debug_and_i2c_examples(self):
        args = [os.environ["NXRS_CONFIG_CLI"], "config", "show", "--app", "event-demo",
                "--platform", "cores3"]
        result = subprocess.run(args, cwd=ROOT, check=True, capture_output=True, text=True)
        report = json.loads(result.stdout)
        symbols = report["symbols"]
        self.assertIn("CONFIG_DEBUG_FEATURES", symbols["DEBUG_ASSERTIONS"]["requires"]["expression"])
        self.assertTrue(any(row["symbol"] == "DEBUG_FEATURES" and row["value"] == "y"
                            for row in symbols["DEBUG_ALERT"]["enabled_by"]))
        self.assertTrue(any(row["symbol"] == "ESP32S3_I2C0" and row["value"] == "y"
                            for row in symbols["I2C"]["enabled_by"]))
        self.assertEqual(symbols["ESP32S3_I2C0_SDAPIN"]["ownership"]["owner"],
                         "resources.sensor_bus.kconfig.ESP32S3_I2C0_SDAPIN")
        self.assertTrue(any(row["kind"] == "board default" and "/board/configs/nsh/defconfig:" in row["source"]
                            for row in symbols["RAW_BINARY"]["provenance"]))
        choice = subprocess.run(args + ["--kconfig-enable", "ESP32S3_DEFAULT_CPU_FREQ_160"],
                                cwd=ROOT, check=True, capture_output=True, text=True)
        symbols = json.loads(choice.stdout)["symbols"]
        self.assertEqual(symbols["ESP32S3_DEFAULT_CPU_FREQ_160"]["choice"]["selected"],
                         "ESP32S3_DEFAULT_CPU_FREQ_160")

    @unittest.skipUnless(os.getenv("NXRS_CONFIG_CLI"), "set NXRS_CONFIG_CLI to the built CLI")
    def test_real_smp_diagnostics_uses_shared_device_clock(self):
        result = subprocess.run([
            os.environ["NXRS_CONFIG_CLI"], "config", "show", "--app", "motion-tracker",
            "--profile", "cores3-tracker-diagnostics",
        ], cwd=ROOT, check=True, capture_output=True, text=True)
        settings = set(json.loads(result.stdout)["config"].splitlines())
        self.assertTrue({
            "CONFIG_SMP=y", "CONFIG_SMP_NCPUS=2", "CONFIG_ARCH_PERF_EVENTS=y",
            "CONFIG_ESP32S3_SYSTIMER_CLOCK=y", "CONFIG_ESP32S3_SYSTIMER_PERF=y",
            "# CONFIG_PERF_OVERFLOW_CORRECTION is not set",
        }.issubset(settings))


if __name__ == "__main__":
    unittest.main()
