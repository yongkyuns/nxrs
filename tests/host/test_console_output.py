"""Execute the console adapter and factory's record-output admission controls.

Only ioctl is replaced. Host headers check call shape and configuration/error
handling, not NuttX ABI, serial ring behavior or physical output latency.
"""
import ctypes as C
import errno
import os
from pathlib import Path
import shutil
import subprocess
import tempfile
import unittest

ROOT = Path(__file__).resolve().parents[2]
SOURCE = ROOT / "hal/console/src/platform/nuttx/ffi/console.c"
FAKES = r"""
#include <errno.h>
#include <stdarg.h>
#include <stdint.h>
#include <sys/ioctl.h>

int test_calls, test_error, test_descriptor, test_request_ok, test_enabled;

int console_hal_test_ioctl(int descriptor, unsigned long request, ...)
{
  va_list arguments;
  va_start(arguments, request);
  unsigned long argument = va_arg(arguments, unsigned long);
  va_end(arguments);

  ++test_calls;
  test_descriptor = descriptor;
  test_request_ok = request == FIONBIO;
  test_enabled = *(int *)(uintptr_t)argument;
  errno = test_error;
  return test_error ? -1 : 0;
}
"""


@unittest.skipUnless(os.name == "posix", "console witness uses POSIX host headers")
class ConsoleOutputTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cc = shutil.which("cc")
        if cc is None:
            raise AssertionError("a host C compiler is required")
        temporary = tempfile.TemporaryDirectory(prefix="nxrs-console-output-")
        cls.addClassCleanup(temporary.cleanup)
        cls.directory = Path(temporary.name)
        (cls.directory / "fakes.c").write_text(FAKES)
        flags = [cc, "-std=c11", "-Wall", "-Wextra", "-Werror", "-fPIC",
                 "-D_DEFAULT_SOURCE", "-Dioctl=console_hal_test_ioctl",
                 "-DFIONSPACE=0x7ffe"]
        cls.fakes = cls.directory / "fakes.o"
        cls.run_command([*flags, "-c", str(cls.directory / "fakes.c"),
                         "-o", str(cls.fakes)])
        cls.variants = {}
        for size in (None, 0, 1, 2, 1024):
            folder = cls.directory / str(size)
            (folder / "nuttx").mkdir(parents=True)
            (folder / "nuttx/config.h").write_text(
                "" if size is None else f"#define CONFIG_SERIAL_CONSOLE_TXBUFSIZE {size}\n")
            adapter = folder / "console.o"
            library = folder / "console.so"
            cls.run_command([*flags, "-I", str(folder), "-c", str(SOURCE),
                             "-o", str(adapter)])
            cls.run_command([cc, "-shared", str(adapter), str(cls.fakes),
                             "-o", str(library)])
            native = C.CDLL(str(library), use_errno=True)
            native.console_nonblocking.argtypes = [C.c_int]
            native.console_nonblocking.restype = C.c_int
            cls.variants[size] = native, adapter

    @staticmethod
    def run_command(command, **kwargs):
        result = subprocess.run(command, capture_output=True, text=True,
                                timeout=60, **kwargs)
        if result.returncode:
            raise AssertionError(result.stdout + result.stderr)

    def test_missing_disabled_and_unusable_rings_do_not_call_ioctl(self):
        for size in (None, 0, 1):
            with self.subTest(size=size):
                native, _ = self.variants[size]
                C.set_errno(0)
                self.assertEqual(native.console_nonblocking(73), -1)
                self.assertEqual(C.get_errno(), errno.EINVAL)
                self.assertEqual(C.c_int.in_dll(native, "test_calls").value, 0)

    def test_valid_rings_preserve_the_nonblocking_ioctl_and_native_errors(self):
        for size in (2, 1024):
            native, _ = self.variants[size]
            for error in (0, errno.EBADF, errno.EINTR, errno.EIO,
                          errno.ENOMEM, errno.ENOTTY, errno.ENOTSUP):
                with self.subTest(size=size, error=error):
                    C.c_int.in_dll(native, "test_calls").value = 0
                    C.c_int.in_dll(native, "test_error").value = error
                    self.assertEqual(native.console_nonblocking(73), -1 if error else 0)
                    self.assertEqual(C.get_errno(), error)
                    for field, expected in (("calls", 1), ("descriptor", 73),
                                            ("request_ok", 1), ("enabled", 1)):
                        self.assertEqual(C.c_int.in_dll(native, "test_" + field).value,
                                         expected)

    def test_factory_rejects_an_existing_nonconsole_device_before_native_setup(self):
        rustc = shutil.which(os.environ.get("RUSTC", "rustc"))
        self.assertIsNotNone(rustc, "a host Rust compiler is required")
        # /dev/null exists and opens for writing on this host. Without the
        # factory guard, the accepting ioctl fake would admit that wrong device.
        with open(os.devnull, "wb"):
            pass
        _, adapter = self.variants[1024]
        binary = self.directory / "factory"
        self.run_command([
            rustc, "--edition=2024", "--test", "-Dwarnings",
            str(ROOT / "tests/host/console_output.rs"),
            "-C", f"link-arg={adapter}", "-C", f"link-arg={self.fakes}",
            "-o", str(binary),
        ], env={**os.environ, "CONSOLE_DEVICE": os.devnull})
        self.run_command([str(binary)])


if __name__ == "__main__":
    unittest.main()
