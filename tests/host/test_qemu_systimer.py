"""Run pinned QEMU SYSTIMER functions against an injected virtual clock, offline."""
import hashlib
import os
from pathlib import Path
import re
import subprocess
import tarfile
import tempfile
import unittest

ROOT = Path(__file__).resolve().parents[2]
PATCH = ROOT / "upstream/qemu/patches/0003-esp-systimer-preserve-fractional-ticks.patch"
QEMU_REV = "7411393a2f61e6f0b05af00276d30780769e0839"
QEMU_SHA256 = "ffa041a08d2eb964efbcc15e0b0fc3b5141344757f5ee22ab4e89f0c4083cf20"
QEMU_ARCHIVE = ROOT / "target/tracker-qemu" / f"qemu-{QEMU_REV}.tar.gz"


class QemuSystimerTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        archive = Path(os.environ.get("NXRS_QEMU_SOURCE_ARCHIVE", QEMU_ARCHIVE))
        if not archive.is_file():
            if "NXRS_QEMU_SOURCE_ARCHIVE" in os.environ:
                raise FileNotFoundError(archive)
            raise unittest.SkipTest("prepare the pinned source with tools/build-tracker-qemu.sh")
        with archive.open("rb") as stream:
            if hashlib.file_digest(stream, "sha256").hexdigest() != QEMU_SHA256:
                raise AssertionError("QEMU source archive does not match the clock test pin")
        temporary = tempfile.TemporaryDirectory(prefix="nxrs-qemu-systimer-")
        cls.addClassCleanup(temporary.cleanup)
        folder = Path(temporary.name)
        source = folder / "hw/timer/esp_systimer.c"
        source.parent.mkdir(parents=True)
        with tarfile.open(archive, "r:gz") as tar:
            prefix = f"qemu-{QEMU_REV}"
            source.write_bytes(tar.extractfile(f"{prefix}/hw/timer/esp_systimer.c").read())
            header = tar.extractfile(f"{prefix}/include/hw/timer/esp_systimer.h").read().decode()
            utils = tar.extractfile(f"{prefix}/include/qemu/host-utils.h").read().decode()
        start = utils.index("static inline uint64_t muldiv64(")
        end = utils.index("\n}", start) + 2
        (folder / "muldiv64.inc").write_text(utils[start:end] + "\n")
        names = ("ESP_SYSTIMER_52BIT_MASK", "ESP_SYSTIMER_CNT_CLK", "ESP_SYSTIMER_CNT_PER_US",
                 "ESP_SYSTIMER_COMP_COUNT", "ESP_SYSTIMER_COUNTER_COUNT")
        constants = [re.search(rf"(?m)^#define {name}\s+.+$", header)[0] for name in names]
        # Preserve the actual counter, comparator and device field declarations.
        structures = header[header.index("typedef struct {"):header.index("typedef struct ESPSysTimerClass")]
        (folder / "systimer_types.inc").write_text("\n".join(constants) + "\n" + structures)
        cls.binaries = {}
        for label in ("original", "patched"):
            if label == "patched":
                subprocess.run(["git", "apply", "--whitespace=error", str(PATCH)], cwd=folder,
                               env={**os.environ, "GIT_CEILING_DIRECTORIES": str(folder.parent)},
                               check=True, capture_output=True)
            text = source.read_text()
            functions = []
            for name in ("esp_systimer_update_counter", "esp_systimer_flush_counter",
                         "esp_systimer_load_counter"):
                start = re.search(rf"(?m)^static void {name}\([^;]*?\)\s*\{{", text)
                if start is None:
                    raise AssertionError(f"missing pinned function: {name}")
                functions.append(text[start.start():text.index("\n}\n", start.end()) + 3])
            (folder / "systimer_functions.inc").write_text("\n".join(functions))
            binary = folder / label
            command = [os.environ.get("CC", "cc"), "-std=c11", "-O2", "-Wall", "-Wextra", "-Werror",
                       "-fsanitize=undefined", "-fno-sanitize-recover=all", "-I", str(folder),
                       str(ROOT / "tests/host/qemu_systimer.c"), "-o", str(binary)]
            result = subprocess.run(command, capture_output=True, text=True)
            if result.returncode:
                raise AssertionError(result.stdout + result.stderr)
            cls.binaries[label] = binary

    def run_case(self, label, case):
        return subprocess.run([str(self.binaries[label]), case], capture_output=True,
                              text=True, timeout=10)

    def test_original_loses_progress_when_reads_partition_ticks(self):
        for case in ("subtick", "partition"):
            with self.subTest(case=case):
                result = self.run_case("original", case)
                self.assertEqual(result.returncode, 1, result.stdout + result.stderr)
                self.assertIn("counter mismatch", result.stderr)

    def test_coarse_whole_tick_updates_keep_existing_behavior(self):
        for label in self.binaries:
            result = self.run_case(label, "coarse")
            self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
            self.assertEqual(result.stderr, "")

    def test_patched_counter_phase_load_wrap_and_large_timestamps(self):
        for case in ("subtick", "partition", "load", "wrap", "large"):
            with self.subTest(case=case):
                result = self.run_case("patched", case)
                self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
                self.assertEqual(result.stderr, "")


if __name__ == "__main__":
    unittest.main()
