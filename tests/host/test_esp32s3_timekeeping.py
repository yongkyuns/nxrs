"""Execute actual SYSTIMER/timekeeping sources with mechanical register reads.

These tests establish tick units, coherent reads and the continuous pre-wrap
counter contract. They do not qualify physical clocks, SMP or sleep retention.
"""
import ctypes
import json
import os
from pathlib import Path
import subprocess
import tempfile
import unittest

ROOT = Path(__file__).resolve().parents[2]
PATCH = "0153-esp32s3-systimer-timekeeping.patch"
TIMER = "arch/xtensa/src/esp32s3/esp32s3_timerisr.c"
CLOCK = "sched/clock/clock_timekeeping.c"
KCONFIG = "arch/xtensa/src/esp32s3/Kconfig"
HEADERS = (
    "nuttx/config.h", "arch/board/board.h", "arch/irq.h", "nuttx/arch.h",
    "nuttx/clock.h", "chip.h", "esp_irq.h", "hardware/esp32s3_system.h",
    "hardware/esp32s3_systimer.h", "periph_ctrl.h", "xtensa.h",
    "nuttx/debug.h", "nuttx/irq.h", "nuttx/clock_notifier.h", "clock/clock.h",
)


class Esp32s3TimekeepingTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        if ctypes.sizeof(ctypes.c_long) != 8:
            raise unittest.SkipTest("native witness uses the recorded LP64 host types")
        temporary = tempfile.TemporaryDirectory(prefix="nxrs-systimer-")
        cls.addClassCleanup(temporary.cleanup)
        folder = Path(temporary.name)
        source = folder / "source"
        revision = subprocess.check_output(
            ["git", "rev-parse", ":external/nuttx"], cwd=ROOT, text=True).strip()
        for name in (TIMER, CLOCK, KCONFIG):
            path = source / name
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_bytes(subprocess.check_output(
                ["git", "-C", str(ROOT / "external/nuttx"), "show", f"{revision}:{name}"]))
        for name in HEADERS:
            path = folder / "include" / name
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_text("/* Mechanical declarations in esp32s3_timekeeping.h. */\n")
        series = json.loads((ROOT / "upstream/build-patches.json").read_text())["nuttx"]["patches"]
        if series.count(PATCH) != 1:
            raise AssertionError("SYSTIMER patch must appear exactly once in the firmware series")
        cls.binaries = {}
        cls.kconfigs = {}
        for name in series:
            if name == PATCH:
                cls.original_timer = (source / TIMER).read_bytes()
                cls.kconfigs["original"] = (source / KCONFIG).read_text()
            subprocess.run(
                ["git", "apply", "--whitespace=error",
                 *["--include=" + path for path in (TIMER, CLOCK, KCONFIG)],
                 str(ROOT / "upstream/nuttx/patches" / name)],
                cwd=source, env={**os.environ, "GIT_CEILING_DIRECTORIES": str(folder)},
                check=True, capture_output=True)
        cls.kconfigs["patched"] = (source / KCONFIG).read_text()
        for tick in (1000, 100, 1):
            for disabled in (False, True):
                binary = folder / f"timer-{tick}-{disabled}"
                command = [os.environ.get("CC", "cc"), "-std=c11", "-O2",
                           "-Wall", "-Wextra", "-Werror", "-Wno-unused-parameter",
                           "-fsanitize=undefined", "-fno-sanitize-recover=all",
                           "-D_POSIX_C_SOURCE=200809L", "-DCONFIG_CLOCK_ADJTIME=1",
                           f"-DWITNESS_TICK_US={tick}", "-I", str(folder / "include"),
                           "-include", str(ROOT / "tests/host/esp32s3_timekeeping.h"),
                           str(source / TIMER), str(source / CLOCK),
                           str(ROOT / "tests/host/esp32s3_timekeeping.c"), "-o", str(binary)]
                if disabled:
                    command.append("-DWITNESS_DISABLED=1")
                built = subprocess.run(command, capture_output=True, text=True)
                if built.returncode:
                    raise AssertionError(built.stdout + built.stderr)
                cls.binaries[tick, disabled] = binary
        original = folder / "original-timer.c"
        original.write_bytes(cls.original_timer)
        # Use the same consumer and repaired clock implementation. The old
        # periodic timer cannot link its required native timekeeping hooks.
        negative = [argument for argument in command if argument != "-DWITNESS_DISABLED=1"]
        negative[negative.index(str(source / TIMER))] = str(original)
        negative[negative.index("-o") + 1] = str(folder / "original-missing-hooks")
        cls.original_link = subprocess.run(negative, capture_output=True, text=True)

    def cases(self, names, disabled=False):
        for tick in (1000, 100, 1):
            for name in names:
                with self.subTest(tick_us=tick, case=name, timekeeping=not disabled):
                    result = subprocess.run([str(self.binaries[tick, disabled]), name],
                                            capture_output=True, text=True, timeout=20)
                    self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
                    self.assertEqual(result.stderr, "")

    def test_counter_range_and_scheduler_tick_units(self):
        self.cases(("range",))

    def test_coherent_relatch_and_valid_wait(self):
        self.cases(("relatch",))

    def test_shared_perf_timestamps_match_monotonic_counter(self):
        self.cases(("perf",))

    def test_repaired_clock_uses_actual_systimer_ticks(self):
        self.cases(("discipline",))

    def test_disabled_timekeeping_keeps_counter_reads_and_no_control_hooks(self):
        self.cases(("range", "relatch"), disabled=True)
        for tick in (1000, 100, 1):
            symbols = subprocess.check_output(["nm", str(self.binaries[tick, True])], text=True)
            self.assertNotRegex(symbols, r"(?m)\s_?up_timer_get(?:tick|mask)$")

    def test_missing_native_hooks_are_the_original_failure(self):
        self.assertNotEqual(self.original_link.returncode, 0)
        self.assertRegex(self.original_link.stderr.lower(), r"undefined (reference|symbol)")
        self.assertIn("up_timer_gettick", self.original_link.stderr)
        self.assertIn("up_timer_getmask", self.original_link.stderr)
        for label, text in self.kconfigs.items():
            block = text.split("config ESP32S3_SYSTIMER_CLOCK\n", 1)[1].split("\nconfig ", 1)[0]
            self.assertIn("depends on !SCHED_TICKLESS", block)
            self.assertEqual("select ARCH_HAVE_TIMEKEEPING" in block, label == "patched")


if __name__ == "__main__":
    unittest.main()
