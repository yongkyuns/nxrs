"""Run the real NuttX stack-monitor function against interrupted procfs reads."""
from pathlib import Path
import subprocess
import tempfile
import unittest


ROOT = Path(__file__).resolve().parents[3]
PATCH = ROOT / 'upstream/nuttx-apps/patches/0009-stackmonitor-discard-incomplete-task-samples.patch'
SOURCE = 'system/stackmonitor/stackmonitor.c'
CONFIG = '''#include <dirent.h>
#include <limits.h>
#define CONFIG_SYSTEM_STACKMONITOR 1
#define CONFIG_TASK_NAME_SIZE 16
#define FAR
#define OK 0
#define DIRENT_ISDIRECTORY(t) ((t) == DT_DIR)
#define sched_lock() ((void)0)
#define sched_unlock() ((void)0)
#define task_create(...) (-1)
'''


class StackMonitorNativeTests(unittest.TestCase):
    def test_retiring_tasks_do_not_publish_incomplete_rows(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            source = root / SOURCE
            source.parent.mkdir(parents=True)
            source.write_bytes(subprocess.check_output([
                'git', '-C', str(ROOT / 'external/nuttx-apps'), 'show', 'HEAD:' + SOURCE]))
            config = root / 'nuttx/config.h'
            config.parent.mkdir()
            config.write_text(CONFIG)
            subprocess.run(['patch', '-s', '-p1', '-i', str(PATCH)], cwd=root, check=True)
            executable = root / 'stackmonitor-test'
            subprocess.run(['cc', '-D_GNU_SOURCE', '-I', str(root), '-I', str(source.parent),
                            str(Path(__file__).with_name('stackmonitor_fixture.c')),
                            '-o', str(executable)], check=True)
            result = subprocess.run([str(executable)], check=True, capture_output=True, text=True)
            # Preserve genuine numeric values, including invalid rows which the
            # downstream qualification must still reject. Failed reads produce no row.
            self.assertEqual([line.split() for line in result.stdout.splitlines()],
                             [['15', '15136', '11872', 'cellular'], ['15', '0', '0', 'cellular']])


if __name__ == '__main__':
    unittest.main()
