"""Execute the actual syslog provider and its native admission/write adapter.

Only NuttX's syslog_write operation is replaced. Regular temporary files
exercise the Rust read adapter; test_ramlog_buffer covers the actual native
ring separately. These host controls do not establish NuttX ABI or latency.
"""
import ctypes as C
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
SOURCE = ROOT / "shared/syslog/src/platform/nuttx/ffi/syslog.c"
REQUIRED = {
    "CONFIG_BUILD_FLAT": "1",
    "CONFIG_SYSLOG": "1",
    "CONFIG_RAMLOG": "1",
    "CONFIG_RAMLOG_SYSLOG": "1",
    "CONFIG_RAMLOG_NONBLOCKING": "1",
    "CONFIG_RAMLOG_BUFSIZE": "4104",
    "CONFIG_SYSLOG_MAX_CHANNELS": "1",
}
FORBIDDEN = (
    "CONFIG_ARCH_SYSLOG", "CONFIG_SYSLOG_NONE",
    "CONFIG_SYSLOG_REGISTER", "CONFIG_SYSLOG_IOCTL", "CONFIG_SYSLOG_INTBUFFER",
    "CONFIG_SYSLOG_DEFAULT", "CONFIG_SYSLOG_CHAR", "CONFIG_SYSLOG_CHARDEV",
    "CONFIG_SYSLOG_CONSOLE", "CONFIG_CONSOLE_SYSLOG", "CONFIG_SYSLOG_FILE",
    "CONFIG_SYSLOG_STREAM", "CONFIG_SYSLOG_RPMSG", "CONFIG_SYSLOG_RPMSG_SERVER",
    "CONFIG_SYSLOG_RTT", "CONFIG_SYSLOG_CDCACM", "CONFIG_SYSLOG_TO_SCHED_NOTE",
)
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
        cls.base = {**REQUIRED, "CONFIG_SYSLOG_DEVPATH": json.dumps(str(cls.device))}
        (cls.directory / "fakes.c").write_text(FAKES)
        cls.flags = [cls.cc, "-std=c11", "-Wall", "-Wextra", "-Werror", "-fPIC"]
        cls.fakes = cls.directory / "fakes.o"
        cls.run_command([*cls.flags, "-c", str(cls.directory / "fakes.c"),
                         "-o", str(cls.fakes)])
        variants = {"valid": cls.base, "valid-smp": {**cls.base, "CONFIG_SMP": "1"}}
        for symbol in cls.base:
            variants["missing-" + symbol] = {k: v for k, v in cls.base.items() if k != symbol}
        for symbol in FORBIDDEN:
            variants["enabled-" + symbol] = {**cls.base, symbol: "1"}
        variants["4088-payload"] = {**cls.base, "CONFIG_RAMLOG_BUFSIZE": "4096"}
        variants["two-channels"] = {**cls.base, "CONFIG_SYSLOG_MAX_CHANNELS": "2"}
        cls.variants = {}
        for name, configuration in variants.items():
            folder = cls.directory / name
            (folder / "nuttx/syslog").mkdir(parents=True)
            (folder / "nuttx/config.h").write_text("".join(
                f"#define {key} {value}\n" for key, value in configuration.items()))
            (folder / "nuttx/syslog/syslog.h").write_text(
                "#include <sys/types.h>\n"
                "ssize_t syslog_write(const char *bytes, size_t len);\n")
            adapter, library = folder / "syslog.o", folder / "syslog.so"
            cls.run_command([*cls.flags, "-I", str(folder), "-c", str(SOURCE),
                             "-o", str(adapter)])
            cls.run_command([cls.cc, "-shared", str(adapter), str(cls.fakes),
                             "-o", str(library)])
            native = C.CDLL(str(library), use_errno=True)
            native.syslog_admit.restype = C.c_int
            native.syslog_device_path.restype = C.c_char_p
            native.syslog_submit.argtypes = [C.c_void_p, C.c_size_t]
            native.syslog_submit.restype = C.c_ssize_t
            cls.variants[name] = native, adapter

    @staticmethod
    def run_command(command, **kwargs):
        result = subprocess.run(command, capture_output=True, text=True,
                                timeout=60, **kwargs)
        if result.returncode:
            raise AssertionError(result.stdout + result.stderr)
        return result.stdout

    def test_every_unqualified_configuration_is_rejected_before_native_write(self):
        message = C.create_string_buffer(b"bounded\n")
        for name, (native, _) in self.variants.items():
            if name in ("valid", "valid-smp"):
                continue
            with self.subTest(configuration=name):
                native.test_reset()
                self.assertEqual(native.syslog_admit(), -1)
                self.assertEqual(C.get_errno(), errno.EINVAL)
                self.assertIsNone(native.syslog_device_path())
                self.assertEqual(native.syslog_submit(message, 8), -1)
                self.assertEqual(C.get_errno(), errno.EINVAL)
                self.assertEqual(C.c_int.in_dll(native, "test_calls").value, 0)

    def test_native_span_is_one_call_with_exact_bytes_and_negative_errno(self):
        native, _ = self.variants["valid"]
        self.assertEqual(native.syslog_admit(), 0)
        self.assertEqual(native.syslog_device_path(), os.fsencode(self.device))
        payload = b"%n\0\xff\n"
        message = C.create_string_buffer(payload)
        for error in (0, errno.EINTR, errno.EIO, errno.ENOMEM, errno.EAGAIN):
            with self.subTest(error=error):
                native.test_reset()
                C.c_int.in_dll(native, "test_error").value = error
                C.set_errno(0)
                self.assertEqual(native.syslog_submit(message, len(payload)),
                                 -1 if error else len(payload))
                self.assertEqual(C.get_errno(), error)
                self.assertEqual(C.c_int.in_dll(native, "test_calls").value, 1)
                self.assertEqual(C.c_size_t.in_dll(native, "test_len").value, len(payload))
                self.assertEqual(bytes((C.c_ubyte * 512).in_dll(native, "test_bytes"))[:len(payload)],
                                 payload)

    def run_provider(self, variant):
        rustc = shutil.which(os.environ.get("RUSTC", "rustc"))
        self.assertIsNotNone(rustc, "a host Rust compiler is required")
        limits = re.findall(r"^pub const MAX_(?:WRITE|READ)_LEN: usize = \d+;$",
                            (ROOT / "shared/syslog/src/lib.rs").read_text(), re.MULTILINE)
        self.assertEqual(len(limits), 2, "read both real capability limits")
        limit_source = self.directory / "limits.rs"
        limit_source.write_text("\n".join(limits) + "\n")
        self.device.write_bytes(bytes(range(256)))
        _, adapter = self.variants[variant]
        binary = self.directory / ("provider-" + variant)
        environment = {**os.environ, "SYSLOG_TEST_FILE": str(self.device),
                       "SYSLOG_TEST_VALID": str(variant in ("valid", "valid-smp")),
                       "SYSLOG_TEST_LIMITS": str(limit_source)}
        self.run_command([
            rustc, "--edition=2024", "-Dwarnings",
            str(ROOT / "tests/host/syslog_output.rs"),
            "-C", f"link-arg={adapter}", "-C", f"link-arg={self.fakes}",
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
                            (ROOT / "shared/syslog/src/lib.rs").read_text(), re.MULTILINE)
        self.assertEqual(len(limits), 2)
        limit_source = self.directory / "restart-limits.rs"
        limit_source.write_text("\n".join(limits) + "\n")
        _, adapter = self.variants["valid"]
        binary = self.directory / "application-restart"
        self.run_command([
            rustc, "--edition=2024", "-Dwarnings",
            str(ROOT / "tests/host/syslog_restart.rs"),
            "-C", "panic=abort",
            "--extern", f"log={libraries['log']}",
            "--extern", f"logging_facade={libraries['logging']}",
            *(arg for directory in sorted(dependency_dirs) for arg in ("-L", f"dependency={directory}")),
            "-C", f"link-arg={adapter}", "-C", f"link-arg={self.fakes}",
            "-o", str(binary),
        ], env={**os.environ, "SYSLOG_TEST_LIMITS": str(limit_source)})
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
