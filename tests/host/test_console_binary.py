"""Qualify binary console I/O, timeout, descriptor ownership and raw restoration.

This executes the actual Rust provider and native adapter on Linux PTYs. A tiny
header shim supplies NuttX's FIONSPACE; all terminal I/O remains real. Target ABI
and USB buffering are separately established by the CoreS3 firmware build.
"""
import os
from pathlib import Path
import pty
import select
import shutil
import subprocess
import tempfile
import termios
import time
import unittest

ROOT = Path(__file__).resolve().parents[2]
SOURCE = ROOT / "hal/console/src/platform/nuttx/ffi/console.c"
SHIM = r"""
#include <errno.h>
#include <poll.h>
#include <stdarg.h>
#include <stdint.h>
#include <stdlib.h>
#include <sys/ioctl.h>

int console_binary_test_ioctl(int descriptor, unsigned long request, ...)
{
  va_list arguments;
  va_start(arguments, request);
  unsigned long argument = va_arg(arguments, unsigned long);
  va_end(arguments);
  if (request == FIONSPACE)
    {
      /* Force partial writes through the provider without replacing write(). */
      *(int *)(uintptr_t)argument = 64;
      return 0;
    }
  if (request == FIONBIO && getenv("PIL_SETUP_FAIL"))
    {
      unsetenv("PIL_SETUP_FAIL");
      errno = EIO;
      return -1;
    }
  return ioctl(descriptor, request, argument);
}

int console_binary_test_poll(struct pollfd *fds, nfds_t count, int timeout)
{
  static int interruptions;
  if (getenv("PIL_INTERRUPT_POLLS") && interruptions++ < 3)
    {
      errno = EINTR;
      return -1;
    }
  return poll(fds, count, timeout);
}
"""


@unittest.skipUnless(os.name == "posix", "binary console test uses POSIX PTYs")
class ConsoleBinaryTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        temporary = tempfile.TemporaryDirectory(prefix="nxrs-console-binary-")
        cls.addClassCleanup(temporary.cleanup)
        cls.directory = Path(temporary.name)
        cls.endpoint = cls.directory / "device"
        (cls.directory / "nuttx").mkdir()
        (cls.directory / "nuttx/config.h").write_text(
            "#define CONFIG_SERIAL_CONSOLE_TXBUFSIZE 256\n")
        (cls.directory / "shim.c").write_text(SHIM)
        cc = shutil.which("cc")
        rustc = shutil.which(os.environ.get("RUSTC", "rustc"))
        if cc is None or rustc is None:
            raise AssertionError("a host C compiler and Rust compiler are required")
        flags = [cc, "-std=c11", "-Wall", "-Wextra", "-Werror", "-D_DEFAULT_SOURCE",
                 "-DFIONSPACE=0x7ffe", "-I", str(cls.directory)]
        adapter = cls.directory / "adapter.o"
        shim = cls.directory / "shim.o"
        cls.command([*flags, "-Dioctl=console_binary_test_ioctl",
                     "-Dpoll=console_binary_test_poll", "-c", str(SOURCE), "-o", str(adapter)])
        cls.command([*flags, "-c", str(cls.directory / "shim.c"), "-o", str(shim)])
        cls.binary = cls.directory / "console"
        cls.command([rustc, "--edition=2024", "-Dwarnings",
                     str(ROOT / "tests/host/console_binary.rs"),
                     "-C", f"link-arg={adapter}", "-C", f"link-arg={shim}",
                     "-o", str(cls.binary)],
                    env={**os.environ, "CONSOLE_DEVICE": str(cls.endpoint)})

    @staticmethod
    def command(command, **kwargs):
        result = subprocess.run(command, capture_output=True, text=True, timeout=60, **kwargs)
        if result.returncode:
            raise AssertionError(result.stdout + result.stderr)

    def start(self, action, **environment):
        self.master, self.slave = pty.openpty()
        self.addCleanup(lambda: os.close(self.slave))
        self.addCleanup(self.close_master)
        self.endpoint.unlink(missing_ok=True)
        self.endpoint.symlink_to(os.ttyname(self.slave))
        self.original = termios.tcgetattr(self.slave)
        self.process = subprocess.Popen([str(self.binary), action],
                                        stdout=subprocess.PIPE, stderr=subprocess.PIPE,
                                        env={**os.environ, **environment})
        self.addCleanup(self.finish)
        return self.process

    def close_master(self):
        if self.master is not None:
            os.close(self.master)
            self.master = None

    def finish(self):
        if self.process.poll() is None:
            self.process.kill()
        self.process.communicate(timeout=2)

    def ready(self):
        self.assertTrue(select.select([self.process.stdout], [], [], 2)[0])
        self.assertEqual(self.process.stdout.readline(), b"ready\n")

    def check_exit(self, restore=True):
        output, error = self.process.communicate(timeout=3)
        self.assertEqual(self.process.returncode, 0, (output + error).decode())
        if restore:
            self.assertEqual(termios.tcgetattr(self.slave), self.original)

    def test_every_byte_survives_raw_mode_and_partial_writes_without_echo(self):
        self.start("echo")
        self.ready()
        raw = termios.tcgetattr(self.slave)
        self.assertEqual(raw[3] & (termios.ECHO | termios.ICANON | termios.ISIG), 0)
        self.assertEqual(raw[1] & termios.OPOST, 0)
        os.write(self.master, bytes(range(256)))
        result = bytearray()
        deadline = time.monotonic() + 2
        while len(result) < 256 and time.monotonic() < deadline:
            if select.select([self.master], [], [], 0.2)[0]:
                result.extend(os.read(self.master, 1024))
        self.assertEqual(result, bytes(range(256)))
        self.check_exit()

    def test_empty_read_times_out_across_interrupted_polls_and_restores(self):
        self.start("timeout", PIL_INTERRUPT_POLLS="1")
        self.ready()
        self.check_exit()

    def test_stalled_reader_times_out_without_blocking_forever(self):
        self.start("write_timeout")
        self.ready()
        self.check_exit()

    def test_disconnect_is_an_io_fault_and_does_not_reuse_uncertain_terminal(self):
        self.start("disconnect")
        self.ready()
        self.close_master()
        self.check_exit(restore=False)

    def test_failed_nonblocking_setup_restores_raw_flags_before_reopen(self):
        self.start("setup_failure", PIL_SETUP_FAIL="1")
        self.check_exit()

    def test_zero_timeout_rejected_and_unbound_provider_remains_unavailable(self):
        self.start("invalid_timeout")
        self.check_exit()


if __name__ == "__main__":
    unittest.main()
