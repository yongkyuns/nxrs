"""Exercise the fixed radio slot allocator from the applied native patch."""
import json
import os
import re
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest

ROOT = Path(__file__).resolve().parents[2]
HEADER = "include/nuttx/mm/fixed_pool.h"
PATCH = ROOT / "upstream/nuttx/patches/0268-esp32s3-reuse-radio-buffers.patch"
ADAPTER = "arch/xtensa/src/esp32s3/esp32s3_wifi_adapter.c"


def prepare_pool_headers(folder):
    (folder / HEADER).parent.mkdir(parents=True)
    subprocess.run(["git", "apply", "--include=" + HEADER, str(PATCH)],
                   cwd=folder, check=True, capture_output=True)
    include = folder / "nuttx"
    include.mkdir()
    (include / "config.h").write_text("#define CONFIG_MM_ALLOC_REQUEST_TRACE 1\n")
    (include / "compiler.h").write_text(
        "#define FAR\n#define aligned_data(n) __attribute__((aligned(n)))\n"
        "#define DEBUGASSERT assert\n#define PANIC() _Exit(77)\n#include <stdlib.h>\n")
    (include / "spinlock.h").write_text('''#include <pthread.h>
typedef pthread_mutex_t spinlock_t;
typedef int irqstate_t;
#define SP_UNLOCKED PTHREAD_MUTEX_INITIALIZER
static inline int spin_lock_irqsave(spinlock_t *lock) {
    pthread_mutex_lock(lock); return 0;
}
static inline void spin_unlock_irqrestore(spinlock_t *lock, int flags) {
    (void)flags; pthread_mutex_unlock(lock);
}
''')


def callback_source(folder):
    adapter = folder / ADAPTER
    adapter.parent.mkdir(parents=True)
    revision = json.loads((ROOT / "upstream/nuttx/release.json").read_text())["revision"]
    adapter.write_bytes(subprocess.check_output(
        ["git", "-C", str(ROOT / "external/nuttx"), "show", f"{revision}:{ADAPTER}"]))
    subprocess.run(["git", "apply", "--include=" + ADAPTER, str(PATCH)],
                   cwd=folder, check=True, capture_output=True)
    source = adapter.read_text()
    # Compile the actual patched allocator callbacks, omitting the
    # unrelated radio driver and its vendor hardware dependencies.
    names = ("esp_malloc", "esp_free", "esp_malloc_internal",
             "esp_realloc_internal", "esp_calloc_internal",
             "esp_wifi_malloc", "esp_wifi_realloc", "esp_wifi_calloc",
             "esp_wifi_zalloc", "esp_event_post_wrapper")
    functions = [re.search(r"^static [^\n]*\b" + name +
                           r"\([^;]*?\)\n\{.*?^\}", source,
                           re.MULTILINE | re.DOTALL).group()
                 for name in names]
    helpers = source[source.index("static atomic_t g_wifi_runtime;"):
                     source.index("#endif /* CONFIG_ESP32S3_RADIO_BUFFER_POOLS */")]
    return (
        "\n".join(function.split("\n{", 1)[0] + ";" for function in functions)
        + "\n" + helpers + "\n" + "\n".join(functions))


class RadioPoolTests(unittest.TestCase):
    def test_wpa_allocator_family_is_selected_together(self):
        patch = ROOT / "upstream/esp-hal-3rdparty/patches/0013-wpa-association-object-pools.patch"
        header = patch.read_text().split("--- a/nuttx/src/esp_event.c", 1)[0]
        selection = "\n".join(
            line[1:] for line in header.splitlines()
            if line.startswith("+") and not line.startswith("+++")
        )
        allocators = ("os_malloc", "os_realloc", "os_zalloc",
                      "os_calloc", "os_free", "os_strdup")
        compiler = [os.environ.get("CC", "cc"), "-E", "-dM", "-x", "c",
                    "-DCONFIG_ESP32S3_RADIO_BUFFER_POOLS=1",
                    "-DCONFIG_ESPRESSIF_WIFI=1"]
        default = subprocess.run(compiler + ["-"], input=selection, text=True,
                                 check=True, capture_output=True).stdout
        for name in allocators:
            self.assertIn(f"#define {name}(", default)
        for override in allocators:
            with self.subTest(override=override):
                custom = subprocess.run(compiler + [f"-D{override}=custom", "-"],
                                        input=selection, text=True, check=True,
                                        capture_output=True).stdout
                self.assertNotIn("esp32s3_wpa_", custom)

    @unittest.skipUnless((ROOT / "external/nuttx" / ADAPTER).is_file(),
                         "requires the pinned NuttX submodule")
    def test_wifi_callbacks_never_enter_heap_while_started(self):
        with tempfile.TemporaryDirectory(prefix="nxrs-radio-callbacks-") as directory:
            folder = Path(directory)
            prepare_pool_headers(folder)
            (folder / "callbacks.h").write_text(callback_source(folder))
            output = folder / "callbacks"
            for count in (8, 32):
                subprocess.run([os.environ.get("CC", "cc"), "-std=c11", "-Wall", "-Werror",
                                "-pthread", "-fsanitize=undefined",
                                "-fno-sanitize-recover=undefined", "-I", str(folder),
                                f"-DCONFIG_ESPRESSIF_WIFI_DYNAMIC_RX_BUFFER_NUM={count}",
                                str(ROOT / "tests/host/esp32s3_radio_callbacks.c"),
                                "-o", str(output)], check=True)
                subprocess.run([str(output)], check=True)

    def test_exhaustion_reuse_alignment_and_concurrent_ownership(self):
        with tempfile.TemporaryDirectory(prefix="nxrs-radio-pool-") as directory:
            folder = Path(directory)
            prepare_pool_headers(folder)
            fixture = folder / "test.c"
            fixture.write_text('''#include <string.h>
#include <pthread.h>
#include "include/nuttx/mm/fixed_pool.h"
FIXED_POOL_DEFINE(pool, 4, 32);
FIXED_POOL_DEFINE(full, 32, 16);
static void *worker(void *arg) {
    (void)arg;
    for (unsigned i = 0; i < 2000; i++) {
        void *p = fixed_pool_alloc(&pool, 24);
        if (p == NULL) continue;
        memset(p, i & 255, 24);
        assert(fixed_pool_size(&pool, p) == 24);
        assert(((unsigned char *)p)[23] == (i & 255));
        assert(fixed_pool_free(&pool, p));
    }
    return NULL;
}
int main(int argc, char **argv) {
    if (argc == 2) {
        unsigned char *ptr = fixed_pool_alloc(&pool, 12);
        assert(ptr);
        if (argv[1][0] == 'd') {
            assert(fixed_pool_free(&pool, ptr));
            fixed_pool_free(&pool, ptr);
        } else {
            fixed_pool_free(&pool, ptr + 1);
        }
        return 1;
    }
    void *all[32];
    for (unsigned i = 0; i < 32; i++) {
        all[i] = fixed_pool_alloc(&full, 16);
        assert(all[i]);
    }
    assert(fixed_pool_alloc(&full, 16) == NULL);
    for (unsigned i = 0; i < 32; i++) assert(fixed_pool_free(&full, all[i]));
    void *slots[4];
    uint32_t stats[5];
    int outside = 0;
    assert(!fixed_pool_free(&pool, &outside));
    assert(fixed_pool_alloc(&pool, 0) == NULL);
    assert(fixed_pool_alloc(&pool, 33) == NULL);
    void *live = fixed_pool_alloc(&pool, 8);
    assert(live);
    memset(live, 0xa5, 8);
    fixed_pool_exhaust_next(&pool);
    assert(fixed_pool_alloc(&pool, 8) == NULL);
    assert(fixed_pool_size(&pool, live) == 8);
    assert(((unsigned char *)live)[7] == 0xa5);
    assert(fixed_pool_free(&pool, live));
    for (unsigned i = 0; i < 4; i++) {
        slots[i] = fixed_pool_alloc(&pool, i + 8);
        assert(slots[i] && (uintptr_t)slots[i] % 16 == 0);
        assert(fixed_pool_size(&pool, slots[i]) == i + 8);
        memset(slots[i], i + 1, i + 8);
    }
    assert(fixed_pool_alloc(&pool, 8) == NULL);
    fixed_pool_stats(&pool, stats);
    assert(stats[0] == 4 && stats[1] == 4 && stats[2] == 4 && stats[4] == 2);
    assert(fixed_pool_free(&pool, slots[1]));
    assert(fixed_pool_alloc(&pool, 24) == slots[1]);
    for (unsigned i = 0; i < 4; i++) {
        if (i != 1) assert(((unsigned char *)slots[i])[0] == i + 1);
        assert(fixed_pool_free(&pool, slots[i]));
    }
    pthread_t workers[4];
    for (unsigned i = 0; i < 4; i++) assert(pthread_create(&workers[i], NULL, worker, NULL) == 0);
    for (unsigned i = 0; i < 4; i++) assert(pthread_join(workers[i], NULL) == 0);
    fixed_pool_stats(&pool, stats);
    assert(stats[1] == 0 && stats[2] == 4 && stats[3] >= 5);
    return 0;
}
''')
            binary = folder / "pool-test"
            subprocess.run([os.environ.get("CC", "cc"), "-std=c11", "-Wall", "-Wextra",
                            "-Werror", "-pthread", "-fsanitize=undefined", "-fno-sanitize-recover=undefined",
                            "-I", str(folder), str(fixture), "-o", str(binary)], check=True)
            subprocess.run([str(binary)], check=True)
            for invalid in ("double-free", "unaligned-free"):
                self.assertEqual(subprocess.run([str(binary), invalid]).returncode, 77)


if __name__ == "__main__":
    if len(sys.argv) == 3 and sys.argv[1] == "--emit-native":
        with tempfile.TemporaryDirectory(prefix="nxrs-radio-native-") as directory:
            fixture = (ROOT / "tests/host/esp32s3_radio_callbacks.c").read_text()
            Path(sys.argv[2]).write_text(fixture.replace(
                '#include "callbacks.h"', callback_source(Path(directory))))
    else:
        unittest.main()
