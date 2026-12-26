"""Run the actual settings policy with an injected portable Store.

The production function, Interval codec, error type and HAL error/trait are
compiled unchanged. Only settings::open and its storage operations are faked.
No production test hook, native flash operation or logger is involved.
"""
import hashlib
import json
import os
from pathlib import Path
import shutil
import subprocess
import tempfile
import unittest

ROOT = Path(__file__).resolve().parents[2]


class TrackerSettingsTests(unittest.TestCase):
    def test_actual_policy_preserves_results_without_fault_allocations(self):
        cargo = shutil.which("cargo")
        rustc = shutil.which(os.environ.get("RUSTC", "rustc"))
        self.assertIsNotNone(cargo, "Cargo is required for the real dependencies")
        self.assertIsNotNone(rustc, "a host Rust compiler is required")
        build = subprocess.run([
            cargo, "build", "--locked", "--lib", "-p", "nxrs-motion-tracker",
            "-p", "nxrs-allocation-probe", "--message-format=json",
        ], cwd=ROOT, capture_output=True, text=True, timeout=180)
        self.assertEqual(build.returncode, 0, build.stdout + build.stderr)
        libraries = {}
        directories = set()
        for line in build.stdout.splitlines():
            artifact = json.loads(line)
            if artifact.get("reason") != "compiler-artifact":
                continue
            for filename in artifact["filenames"]:
                path = Path(filename)
                # Transitive proc-macro libraries also need to be discoverable
                # when this fixture links the real production dependencies.
                directories.add(path.parent)
                if filename.endswith(".rlib"):
                    libraries[artifact["target"]["name"]] = path
        required = ("settings", "navigation", "watchdog", "touch", "time", "log",
                    "text", "nxrs_allocation_probe", "navigation_telemetry", "tls",
                    "execution", "connectivity", "battery")
        self.assertTrue(set(required) <= libraries.keys())
        source_path = ROOT / "app/motion-tracker/src/lib.rs"
        source_bytes = source_path.read_bytes()
        source = source_path.read_text()
        self.assertEqual(source.count("\nfn preferences("), 1)
        start = source.index("fn preferences(")
        end = source.index("\npub fn run(", start)
        function = source[start:end]
        self.assertTrue(function.rstrip().endswith("}"))
        with tempfile.TemporaryDirectory(prefix="nxrs-tracker-settings-") as temporary:
            directory = Path(temporary)
            generated = directory / "policy.rs"
            generated.write_text(function)
            program = directory / ("settings-policy.exe" if os.name == "nt"
                                   else "settings-policy")
            command = [
                rustc, "--edition=2021", "-Dwarnings", "-C", "panic=abort",
                str(ROOT / "tests/host/tracker_settings.rs"), "-o", str(program),
            ]
            for path in sorted(directories):
                command += ["-L", f"dependency={path}"]
            for name in required:
                alias = "settings_hal" if name == "settings" else name
                command += ["--extern", f"{alias}={libraries[name]}"]
            compiled = subprocess.run(
                command, env={**os.environ, "TRACKER_SETTINGS_FUNCTION": str(generated)},
                capture_output=True, text=True, timeout=60)
            self.assertEqual(compiled.returncode, 0, compiled.stdout + compiled.stderr)
            result = subprocess.run([str(program)], capture_output=True, text=True,
                                    timeout=30)
            print("SETTINGS_SOURCE " + json.dumps({
                "function_sha256": hashlib.sha256(function.encode()).hexdigest(),
                "lib_sha256": hashlib.sha256(source_bytes).hexdigest(),
            }, sort_keys=True))
            print(result.stdout.strip())
            self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
            self.assertIn("SETTINGS_POLICY cases=56 zero_call_windows=56 controls=2",
                          result.stdout)


if __name__ == "__main__":
    unittest.main()
