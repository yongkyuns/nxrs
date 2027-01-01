"""Regression for the NuttX work queue/watchdog lock order on SMP."""
import json
import os
from pathlib import Path
import re
import subprocess
import tempfile
import unittest

ROOT = Path(__file__).resolve().parents[2]
PATCH = "0266-workqueue-irq-lock-order.patch"
FILES = [f"sched/wqueue/{name}" for name in
         ("wqueue.h", "kwork_queue.c", "kwork_cancel.c", "kwork_thread.c", "kwork_notifier.c")]


def native_function(source, name):
    start = re.search(r"^(?:static inline_function\n|static )?(?:bool|int|void) " + name + r"\([^;]*?\)\n\{", source, re.M)
    if start is None:
        raise ValueError(name)
    return source[start.start():source.index("\n}\n", start.end())+3]


class WorkQueueLockTest(unittest.TestCase):
    def test_delayed_and_immediate_operations_share_the_irq_lock(self):
        revision = subprocess.check_output(["git", "rev-parse", ":external/nuttx"], cwd=ROOT, text=True).strip()
        def upstream(path):
            return subprocess.check_output(["git", "-C", str(ROOT/"external/nuttx"), "show", f"{revision}:{path}"], text=True)
        with tempfile.TemporaryDirectory(prefix="nxrs-wqueue-") as tmp:
            tmp = Path(tmp)
            for path in (*FILES, "include/nuttx/list.h", "include/nuttx/list_type.h"):
                dest = tmp/path
                dest.parent.mkdir(parents=True, exist_ok=True)
                dest.write_text(upstream(path))
            (tmp/"include/nuttx/compiler.h").write_text("#define FAR\n")
            series = json.loads((ROOT/"upstream/build-patches.json").read_text())["nuttx"]["patches"]
            env = {**os.environ, "GIT_CEILING_DIRECTORIES": str(tmp.parent)}
            def apply(name):
                patch = ROOT/"upstream/nuttx/patches"/name
                if any(f"diff --git a/{path} " in patch.read_text() for path in FILES):
                    subprocess.run(["git", "apply", *["--include="+path for path in FILES], str(patch)], cwd=tmp, env=env, check=True, capture_output=True)
            for name in series[:series.index(PATCH)]:
                apply(name)
            def build_and_run():
                functions = []
                for path, names in [(FILES[0], ["work_insert_pending", "work_remove", "work_timer_reset"]),
                                    (FILES[1], ["work_queue_next_wq", "work_queue_wq"]),
                                    (FILES[2], ["work_qcancel"])]:
                    functions.extend(native_function((tmp/path).read_text(), name) for name in names)
                (tmp/"work_queue.inc").write_text("\n".join(functions))
                binary = tmp/"work-queue"
                subprocess.run(["cc", "-std=c11", "-Wall", "-Werror", "-Wno-unused-function", "-I", str(tmp), "-I", str(tmp/"include"), str(ROOT/"tests/host/work_queue_lock.c"), "-o", str(binary)], check=True, capture_output=True)
                return subprocess.run([str(binary)], cwd=tmp, capture_output=True, text=True)
            baseline = build_and_run()
            self.assertNotEqual(baseline.returncode, 0, "old queue lock admitted inverse nesting")
            self.assertIn("bad_order", baseline.stderr)
            for name in series[series.index(PATCH):]:
                apply(name)
            result = build_and_run()
            self.assertEqual(result.returncode, 0, result.stdout + result.stderr)


if __name__ == "__main__":
    unittest.main()
