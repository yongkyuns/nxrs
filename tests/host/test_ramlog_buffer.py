"""Execute pinned native RAMLOG with fake OS edges, never an emulated device.

The driver and intrusive list implementation are unmodified upstream files.
Critical sections use a host mutex solely to check mutual exclusion and balance;
this establishes neither NuttX interrupt latency nor target scheduling behavior.
"""
from concurrent.futures import ThreadPoolExecutor
import ctypes as C
import errno
import hashlib
import json
import os
from pathlib import Path
import shutil
import subprocess
import tempfile
import unittest

ROOT = Path(__file__).resolve().parents[2]
FIXTURE = ROOT / "tests/host/fixtures/ramlog-native"


def source_bytes(path):
    # Preserve the source comparison on Windows checkouts with CRLF conversion.
    return path.read_bytes().replace(b"\r\n", b"\n")


class RamlogSourceTests(unittest.TestCase):
    def test_fixture_matches_the_pinned_native_source_and_active_patch_scope(self):
        provenance = json.loads((FIXTURE / "provenance.json").read_text())
        release = json.loads((ROOT / "upstream/nuttx/release.json").read_text())
        self.assertEqual(provenance["revision"], release["revision"])
        for name, digest in provenance["files"].items():
            with self.subTest(file=name):
                self.assertEqual(hashlib.sha256(source_bytes(FIXTURE / name)).hexdigest(), digest)
                upstream = ROOT / "external/nuttx" / name
                if upstream.is_file():
                    self.assertEqual(source_bytes(upstream), source_bytes(FIXTURE / name))
        # If an active patch changes one of these files, this raw-upstream
        # witness must be updated to exercise the actual product source.
        for patch in (ROOT / "upstream/nuttx/patches").glob("*.patch"):
            changed = [line.removeprefix("+++ b/").split("\t", 1)[0]
                       for line in patch.read_text().splitlines() if line.startswith("+++ b/")]
            self.assertFalse(set(changed) & set(provenance["files"]),
                             f"update RAMLOG witness for active patch {patch.name}")


@unittest.skipUnless(os.name == "posix", "native witness requires a POSIX host C compiler")
class RamlogBufferTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cc = shutil.which("cc")
        if cc is None:
            raise AssertionError("a host C compiler is required")
        temporary = tempfile.TemporaryDirectory(prefix="nxrs-ramlog-")
        cls.addClassCleanup(temporary.cleanup)
        directory = Path(temporary.name)
        # The copied native list headers remain real. All other kernel inputs
        # are the small host edge declarations in os.h.
        headers = [
            "nuttx/config.h", "nuttx/debug.h", "sys/boardctl.h",
            "nuttx/arch.h", "nuttx/init.h", "nuttx/kmalloc.h",
            "nuttx/spinlock.h", "nuttx/semaphore.h", "nuttx/fs/fs.h",
            "nuttx/fs/ioctl.h", "nuttx/syslog/ramlog.h", "nuttx/compiler.h",
            "nuttx/irq.h", "poll.h",
        ]
        for name in headers:
            path = directory / name
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_text('#include "os.h"\n')
        cls.variants = {}
        for total_bytes in (4096, 4104):
            library = directory / f"ramlog-{total_bytes}.so"
            command = [cc, "-std=c11", "-Wall", "-Wextra", "-Werror",
                       "-Wno-unused-parameter", "-Wno-missing-field-initializers",
                       "-fPIC", "-shared", "-pthread", "-I", str(directory),
                       "-I", str(FIXTURE), "-I", str(FIXTURE / "include"),
                       f"-DCONFIG_RAMLOG_BUFSIZE={total_bytes}",
                       str(FIXTURE / "witness.c"), "-o", str(library)]
            result = subprocess.run(command, capture_output=True, text=True, timeout=60)
            if result.returncode:
                raise AssertionError(result.stdout + result.stderr)
            native = C.CDLL(str(library))
            native.fixture_counter.argtypes = [C.c_int]
            native.fixture_counter.restype = C.c_size_t
            native.fixture_seed_empty.argtypes = [C.c_uint32]
            native.fixture_write.argtypes = [C.c_char_p, C.c_size_t]
            native.fixture_write.restype = C.c_ssize_t
            native.fixture_read.argtypes = [C.c_void_p, C.c_size_t]
            native.fixture_read.restype = C.c_ssize_t
            cls.variants[total_bytes] = native

    def setUp(self):
        self.native = self.variants[4104]
        self.native.fixture_reset()
        self.opened = False

    def tearDown(self):
        if self.opened:
            self.assertEqual(self.native.fixture_close(), 0)
        self.assertEqual(self.native.fixture_counter(9), 0, "critical section leaked")

    def open(self):
        self.assertEqual(self.native.fixture_open(), 0)
        self.opened = True

    def write(self, data):
        self.assertEqual(self.native.fixture_write(data, len(data)), len(data))

    def read(self, size=96):
        buffer = C.create_string_buffer(size)
        count = self.native.fixture_read(buffer, size)
        self.assertGreaterEqual(count, 0)
        self.assertLessEqual(count, size)
        return buffer.raw[:count]

    def test_first_write_initializes_once_and_early_boot_does_not_schedule(self):
        self.native.fixture_ready(0)
        self.write(b"boot\n")
        self.assertEqual(self.native.fixture_counter(3), 4104)
        self.assertEqual(self.native.fixture_counter(6), 1)
        self.assertEqual(self.native.fixture_counter(7), 0)
        self.assertEqual(self.native.fixture_counter(0), 0)
        self.native.fixture_ready(1)
        self.open()
        self.write(b"task\n")
        self.assertEqual(self.native.fixture_counter(3), 4104)
        self.assertEqual(self.read(), b"boot\ntask\n")

    def test_empty_is_temporary_and_read_write_need_no_allocation_after_open(self):
        self.open()
        self.assertEqual(self.native.fixture_counter(0), 1)
        self.assertEqual(self.native.fixture_counter(2), self.native.fixture_counter(11))
        self.assertEqual(self.native.fixture_counter(10), 8)
        self.assertEqual(self.native.fixture_counter(12), 4096)
        self.assertEqual(self.read(), b"")
        for _ in range(20):
            self.write(b"fresh\n")
            self.assertEqual(self.read(3), b"fre")
            self.assertEqual(self.read(), b"sh\n")
            self.assertEqual(self.read(), b"")
        self.assertEqual(self.native.fixture_counter(0), 1)
        self.assertEqual(self.native.fixture_counter(1), 0)
        self.assertEqual(self.native.fixture_close(), 0)
        self.opened = False
        self.assertEqual(self.native.fixture_counter(1), 1)

    def test_open_allocation_failure_leaves_no_reader_or_critical_section(self):
        self.native.fixture_fail_allocation(1)
        self.assertEqual(self.native.fixture_open(), -errno.ENOMEM)
        self.assertEqual(self.native.fixture_counter(5), 0)
        self.native.fixture_fail_allocation(0)
        self.open()
        self.write(b"recovered\n")
        self.assertEqual(self.read(), b"recovered\n")

    def test_byte_overwrite_keeps_latest_bytes_without_a_record_boundary(self):
        self.open()
        line = b"native diagnostic record\n"
        data = line * 220
        for start in range(0, len(data), 256):
            self.write(data[start:start + 256])
        retained = b""
        while part := self.read():
            retained += part
        self.assertEqual(retained, data[-4096:])
        self.assertFalse(retained.startswith(line), "control must start inside a record")
        self.assertEqual(self.native.fixture_counter(0), 1)

    def test_large_native_write_keeps_suffix_and_returns_requested_count(self):
        self.open()
        data = bytes(range(256)) * 20
        self.write(data)
        self.assertEqual(self.read(4096), data[-4096:])
        self.assertEqual(self.read(), b"")

    def test_product_write_and_drain_copy_only_the_requested_budget(self):
        self.open()
        self.write(b"x" * 256)
        copied = self.native.fixture_counter(4)
        entries = self.native.fixture_counter(5)
        self.assertEqual(self.read(96), b"x" * 96)
        self.assertEqual(self.native.fixture_counter(4) - copied, 96)
        self.assertEqual(self.native.fixture_counter(5) - entries, 1)
        copied = self.native.fixture_counter(4)
        entries = self.native.fixture_counter(5)
        self.write(b"y" * 256)
        self.assertEqual(self.native.fixture_counter(4) - copied, 256)
        self.assertEqual(self.native.fixture_counter(5) - entries, 1)
        self.assertEqual(self.native.fixture_counter(3), 4104)
        self.assertEqual(self.native.fixture_counter(0), 1)

    def test_power_of_two_payload_preserves_order_across_uint32_head_wrap(self):
        data = bytes(range(1, 65))
        observed = {}
        for total_bytes, native in self.variants.items():
            native.fixture_reset()
            self.assertEqual(native.fixture_open(), 0)
            try:
                native.fixture_seed_empty(2**32 - 32)
                self.assertEqual(native.fixture_write(data[:48], 48), 48)
                self.assertEqual(native.fixture_write(data[48:], 16), 16)
                buffer = C.create_string_buffer(64)
                self.assertEqual(native.fixture_read(buffer, 64), 64)
                observed[total_bytes] = buffer.raw
            finally:
                self.assertEqual(native.fixture_close(), 0)
        self.assertEqual(observed[4104], data)
        # 4096 total leaves 4088 payload bytes. This real-driver negative
        # control detects modulo discontinuity when the uint32 head wraps.
        self.assertNotEqual(observed[4096], data)

    def test_concurrent_native_writes_remain_indivisible_under_critical_sections(self):
        self.open()
        records = [bytes([index]) * 32 for index in range(64)]
        with ThreadPoolExecutor(max_workers=4) as threads:
            counts = list(threads.map(lambda data: self.native.fixture_write(data, len(data)), records))
        self.assertEqual(counts, [32] * 64)
        data = self.read(4096)
        self.assertEqual(len(data), 2048)
        self.assertCountEqual([data[start:start + 32] for start in range(0, len(data), 32)], records)
        self.assertEqual(self.native.fixture_counter(0), 1)
        self.assertEqual(self.native.fixture_counter(9), 0)

    def test_concurrent_reader_and_writer_preserve_a_stream_without_overflow(self):
        self.open()
        expected = bytes(range(256)) * 8

        def producer():
            for start in range(0, len(expected), 32):
                data = expected[start:start + 32]
                self.assertEqual(self.native.fixture_write(data, len(data)), len(data))

        def consumer():
            received = b""
            for _ in range(10000):
                received += self.read()
                if len(received) == len(expected):
                    return received
            raise AssertionError("reader did not observe all published bytes")

        with ThreadPoolExecutor(max_workers=2) as threads:
            reader = threads.submit(consumer)
            writer = threads.submit(producer)
            writer.result(timeout=5)
            self.assertEqual(reader.result(timeout=5), expected)
        self.assertEqual(self.native.fixture_counter(0), 1)
        self.assertEqual(self.native.fixture_counter(9), 0)


if __name__ == "__main__":
    unittest.main()
