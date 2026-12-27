"""Qualify the shared Rust syslog publisher, reader and logger lifecycle.

The native variadic call is replaced at the libc boundary. Native RAMLOG
behavior is exercised independently by test_ramlog_buffer and target tests.
"""
import json
import os
from pathlib import Path
import subprocess
import tempfile
import unittest

ROOT = Path(__file__).resolve().parents[2]
FAKES = r"""
#include <assert.h>
#include <stdarg.h>
#include <stddef.h>
#include <string.h>

int test_calls, test_priority;
size_t test_len;
unsigned char test_bytes[512];
static void (*test_before_first_write)(void);
void test_set_before_first_write(void (*hook)(void)) { test_before_first_write = hook; }
void test_reset(void) {
  test_calls = test_priority = 0;
  test_len = 0;
  test_before_first_write = NULL;
}
void test_syslog(int priority, const char *format, ...) {
  ++test_calls;
  if (test_calls == 1 && test_before_first_write) test_before_first_write();
  assert(strcmp(format, "%.*s") == 0);
  va_list args;
  va_start(args, format);
  int len = va_arg(args, int);
  const char *bytes = va_arg(args, const char *);
  va_end(args);
  assert(len >= 0 && (size_t)len <= sizeof(test_bytes));
  test_priority = priority;
  test_len = (size_t)len;
  memcpy(test_bytes, bytes, test_len);
}
"""


@unittest.skipUnless(os.name == "posix", "syslog tests require POSIX host tools")
class SyslogOutputTests(unittest.TestCase):
    @classmethod
    def run_command(cls, command, **kwargs):
        result = subprocess.run(command, capture_output=True, text=True,
                                timeout=120, **kwargs)
        if result.returncode:
            raise AssertionError(result.stdout + result.stderr)
        return result.stdout

    @classmethod
    def setUpClass(cls):
        temporary = tempfile.TemporaryDirectory(prefix="nxrs-syslog-output-")
        cls.addClassCleanup(temporary.cleanup)
        directory = Path(temporary.name)
        cls.device = directory / "native-ring-read-fixture"
        source = directory / "fakes.c"
        source.write_text(FAKES)
        fakes = directory / "fakes.o"
        cls.run_command(["cc", "-std=c11", "-Wall", "-Wextra", "-Werror",
                         "-c", str(source), "-o", str(fakes)])
        lines = cls.run_command(["cargo", "build", "--locked", "--lib", "-p",
                                 "nxrs-log-router", "--message-format=json"], cwd=ROOT)
        artifacts = [json.loads(line) for line in lines.splitlines()]
        log = next(Path(name) for artifact in artifacts
                   if artifact.get("reason") == "compiler-artifact"
                   and artifact["target"]["name"] == "log"
                   for name in artifact["filenames"] if name.endswith(".rlib"))
        cls.binaries = {}
        for valid in (True, False):
            binary = directory / f"provider-{valid}"
            env = {**os.environ, "SYSLOG_TEST_FILE": str(cls.device),
                   "SYSLOG_TEST_VALID": str(valid)}
            env.pop("NXRS_SYSLOG_DEVICE", None)
            if valid:
                env["NXRS_SYSLOG_DEVICE"] = str(cls.device)
            cls.run_command([
                os.environ.get("RUSTC", "rustc"), "--edition=2024", "-Dwarnings",
                "--cfg", 'platform="nuttx"',
                *(["--cfg", "os_ramlog"] if valid else []),
                str(ROOT / "tests/host/syslog_output.rs"),
                "--extern", f"log={log}", "-L", f"dependency={log.parent}",
                "-C", "panic=abort", "-C", f"link-arg={fakes}", "-o", str(binary),
            ], env=env)
            cls.binaries[valid] = binary

    def run_case(self, valid, case):
        self.device.write_bytes(bytes(range(256)))
        output = self.run_command([str(self.binaries[valid]), case])
        self.assertIn(f"syslog {case} PASS", output)
        print(output.strip())

    def test_provider_priority_bounds_read_lifetime_and_allocations(self):
        self.run_case(True, "provider")

    def test_invalid_native_and_unbound_are_distinct(self):
        self.run_case(False, "provider")

    def test_logger_restart_overlap_and_foreign_backend(self):
        for case in ("own", "busy", "foreign"):
            with self.subTest(case=case):
                self.run_case(True, case)


if __name__ == "__main__":
    unittest.main()
