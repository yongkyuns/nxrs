"""Execute the actual Rust syslog provider with the native libc symbol replaced.

Only NuttX's syslog_write operation is replaced. Regular temporary files
exercise the Rust read adapter; test_ramlog_buffer covers the actual native
ring separately. These host controls do not establish NuttX ABI or latency.
"""
import errno
import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import tempfile
import unittest

ROOT = Path(__file__).resolve().parents[2]
FAKES = r"""
#include <errno.h>
#include <stddef.h>
#include <string.h>
#include <sys/types.h>

int test_calls, test_error, test_short;
size_t test_len;
unsigned char test_bytes[512];
static void (*test_before_first_write)(void);

void test_set_before_first_write(void (*hook)(void))
{
  test_before_first_write = hook;
}

void test_reset(void)
{
  test_calls = test_error = test_short = 0;
  test_len = 0;
  test_before_first_write = NULL;
}

ssize_t syslog_write(const char *bytes, size_t len)
{
  ++test_calls;
  if (test_calls == 1 && test_before_first_write) test_before_first_write();
  test_len = len;
  if (len > sizeof(test_bytes)) return -E2BIG;
  memcpy(test_bytes, bytes, len);
  if (test_error) return -test_error;
  return test_short && len ? len - 1 : len;
}
"""


@unittest.skipUnless(os.name == "posix", "syslog witness uses POSIX host headers")
class SyslogOutputTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.cc = shutil.which("cc")
        if cls.cc is None:
            raise AssertionError("a host C compiler is required")
        temporary = tempfile.TemporaryDirectory(prefix="nxrs-syslog-output-")
        cls.addClassCleanup(temporary.cleanup)
        cls.directory = Path(temporary.name)
        cls.device = cls.directory / "native-ring-read-fixture"
        (cls.directory / "fakes.c").write_text(FAKES)
        cls.flags = [cls.cc, "-std=c11", "-Wall", "-Wextra", "-Werror", "-fPIC"]
        cls.fakes = cls.directory / "fakes.o"
        cls.run_command([*cls.flags, "-c", str(cls.directory / "fakes.c"),
                         "-o", str(cls.fakes)])
    @staticmethod
    def run_command(command, **kwargs):
        result = subprocess.run(command, capture_output=True, text=True,
                                timeout=60, **kwargs)
        if result.returncode:
            raise AssertionError(result.stdout + result.stderr)
        return result.stdout

    def run_provider(self, variant):
        rustc = shutil.which(os.environ.get("RUSTC", "rustc"))
        self.assertIsNotNone(rustc, "a host Rust compiler is required")
        limits = re.findall(r"^pub const MAX_(?:WRITE|READ)_LEN: usize = \d+;$",
                            (ROOT / "os/src/syslog.rs").read_text(), re.MULTILINE)
        self.assertEqual(len(limits), 2, "read both real capability limits")
        limit_source = self.directory / "limits.rs"
        limit_source.write_text("\n".join(limits) + "\n")
        self.device.write_bytes(bytes(range(256)))
        valid = variant in ("valid", "valid-smp")
        binary = self.directory / ("provider-" + variant)
        environment = {**os.environ, "SYSLOG_TEST_FILE": str(self.device),
                       "SYSLOG_TEST_VALID": str(valid),
                       "SYSLOG_TEST_EAGAIN": str(errno.EAGAIN),
                       "SYSLOG_TEST_LIMITS": str(limit_source)}
        environment.pop("NXRS_SYSLOG_DEVICE", None)
        if valid:
            environment["NXRS_SYSLOG_DEVICE"] = str(self.device)
        self.run_command([
            rustc, "--edition=2024", "-Dwarnings",
            *(["--cfg", "os_ramlog"] if valid else []),
            str(ROOT / "tests/host/syslog_output.rs"),
            "-C", f"link-arg={self.fakes}",
            "-o", str(binary),
        ], env=environment)
        output = self.run_command([str(binary)], env=environment)
        self.assertIn("allocator_positive_control=1", output)
        print(output.strip())

    def test_actual_provider_budget_errors_lifetime_and_allocation_windows(self):
        self.run_provider("valid")
        self.run_provider("valid-smp")

    def test_actual_provider_keeps_invalid_native_and_unbound_distinct(self):
        self.run_provider("missing-CONFIG_RAMLOG")

    def restart_binary(self):
        if hasattr(self.__class__, "restart_program"):
            return self.__class__.restart_program
        cargo = shutil.which("cargo")
        rustc = shutil.which(os.environ.get("RUSTC", "rustc"))
        self.assertIsNotNone(cargo, "Cargo is required for the real logging facade")
        self.assertIsNotNone(rustc, "a host Rust compiler is required")
        messages = self.run_command([
            cargo, "build", "--locked", "--lib", "-p", "nxrs-log-router",
            "--message-format=json",
        ], cwd=ROOT)
        libraries = {}
        dependency_dirs = set()
        for line in messages.splitlines():
            artifact = json.loads(line)
            if artifact.get("reason") != "compiler-artifact":
                continue
            name = artifact["target"]["name"]
            dependency_dirs.update(Path(path).parent for path in artifact["filenames"] if path.endswith(".rlib"))
            if name in ("log", "logging"):
                libraries[name] = next(Path(path) for path in artifact["filenames"]
                                       if path.endswith(".rlib"))
        self.assertEqual(set(libraries), {"log", "logging"})
        limits = re.findall(r"^pub const MAX_(?:WRITE|READ)_LEN: usize = \d+;$",
                            (ROOT / "os/src/syslog.rs").read_text(), re.MULTILINE)
        self.assertEqual(len(limits), 2)
        limit_source = self.directory / "restart-limits.rs"
        limit_source.write_text("\n".join(limits) + "\n")
        binary = self.directory / "application-restart"
        self.run_command([
            rustc, "--edition=2024", "-Dwarnings", "--cfg", "os_ramlog",
            str(ROOT / "tests/host/syslog_restart.rs"),
            "-C", "panic=abort",
            "--extern", f"log={libraries['log']}",
            "--extern", f"logging_facade={libraries['logging']}",
            *(arg for directory in sorted(dependency_dirs) for arg in ("-L", f"dependency={directory}")),
            "-C", f"link-arg={self.fakes}",
            "-o", str(binary),
        ], env={**os.environ, "SYSLOG_TEST_LIMITS": str(limit_source),
                 "NXRS_SYSLOG_DEVICE": str(self.device)})
        self.__class__.restart_program = binary
        return binary

    def test_actual_application_reuses_own_native_logger_and_refuses_busy_start(self):
        binary = self.restart_binary()
        for case in ("own", "busy"):
            # Each process owns the real log crate's one-time global state.
            output = self.run_command([str(binary), case])
            self.assertIn(f"syslog_restart {case} PASS", output)
            print(output.strip())

    def test_actual_application_refuses_foreign_logger_without_invoking_it(self):
        output = self.run_command([str(self.restart_binary()), "foreign"])
        self.assertIn("syslog_restart foreign PASS", output)
        print(output.strip())


if __name__ == "__main__":
    unittest.main()
