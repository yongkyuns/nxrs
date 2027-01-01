"""Exercise the registered ESP mbedTLS allocator patch with native stubs."""

from pathlib import Path
import hashlib
import json
import re
import shutil
import subprocess
import sys
import tempfile
import unittest


ROOT = Path(__file__).resolve().parents[2]
PATCH = ROOT / "upstream/esp-hal-3rdparty/patches/0001-mbedtls-pair-configured-allocators.patch"
APPLICATOR = ROOT / "tools/apply-nuttx-patches.py"
SOURCE = "components/mbedtls/port/esp_mem.c"
INTR_SOURCE = "components/esp_hw_support/intr_alloc.c"
INTR_PATCH = ROOT / "upstream/esp-hal-3rdparty/patches/0002-intr-alloc-pair-capability-allocators.patch"
IPC_SOURCE = "nuttx/src/components/esp_system/esp_ipc.c"
IPC_BOOT_PATCH = PATCH.parent / "0011-ipc-run-local-callbacks-during-boot.patch"
IPC_WAIT_PATCH = PATCH.parent / "0015-ipc-preserve-synchronous-acknowledgement.patch"
WPA_FIXTURE = ROOT / "tests/host/fixtures/esp-wpa-aes"
WPA_PREIMAGES = {
    "aes.h": "078b9b925089a7bc8ce08408f60b2017acd5fa82f5241eedae133ef4a85c5261",
    "crypto.h": "6c04fc7a367ee88cbbc72587bbf14b7d37c523b5e86de0e3bacfc3e105437a0b",
}

STUBS = {
    "esp_attr.h": "",
    "sdkconfig.h": "",
    "esp_mem.h": "#include <stddef.h>\n",
    "platform/os.h": "",
    "esp_heap_caps.h": r"""
#include <stddef.h>
enum { MALLOC_CAP_INTERNAL = 1, MALLOC_CAP_8BIT = 2,
       MALLOC_CAP_SPIRAM = 4, MALLOC_CAP_IRAM_8BIT = 8 };
void *mock_libc_calloc(size_t, size_t);
void mock_libc_free(void *);
void *heap_caps_calloc(size_t, size_t, int);
void *heap_caps_calloc_prefer(size_t, size_t, int, int, int);
void heap_caps_free(void *);
""",
}

HARNESS = r"""
#include <stddef.h>
#include <stdio.h>
#include <string.h>
#include "esp_heap_caps.h"

enum { LIBC = 1, CAPS = 2, CAPS_PREFER = 3 };
static unsigned char allocation[4096];
static int alloc_domain, free_domain, seen_caps, seen_caps2;
static int alloc_calls, free_calls, fail_next;

void *esp_mbedtls_mem_calloc(size_t, size_t);
void esp_mbedtls_mem_free(void *);

static void *record_alloc(int domain, int caps, int caps2)
{
  alloc_domain = domain;
  seen_caps = caps;
  seen_caps2 = caps2;
  alloc_calls++;
  if (fail_next) { fail_next = 0; return NULL; }
  memset(allocation, 0, sizeof(allocation));
  return allocation;
}

void *mock_libc_calloc(size_t n, size_t size)
{ (void)n; (void)size; return record_alloc(LIBC, 0, 0); }
void mock_libc_free(void *ptr)
{ if (ptr != allocation && ptr != NULL) __builtin_abort(); free_domain = LIBC; free_calls++; }
void *heap_caps_calloc(size_t n, size_t size, int caps)
{ (void)n; (void)size; return record_alloc(CAPS, caps, 0); }
void *heap_caps_calloc_prefer(size_t n, size_t size, int count, int caps, int caps2)
{ (void)n; (void)size; if (count != 2) __builtin_abort(); return record_alloc(CAPS_PREFER, caps, caps2); }
void heap_caps_free(void *ptr)
{ if (ptr != allocation && ptr != NULL) __builtin_abort(); free_domain = CAPS; free_calls++; }

static int check(int ok, const char *what)
{
  if (!ok) fprintf(stderr, "allocator assertion failed: %s\n", what);
  return ok ? 0 : 1;
}

int main(void)
{
#if defined(CONFIG_MBEDTLS_CUSTOM_MEM_ALLOC)
  return check(1, "custom allocator leaves port functions unused");
#else
  size_t size = TEST_SIZE;
  void *ptr = esp_mbedtls_mem_calloc(1, size);
  if (check(ptr == allocation, "allocation returned") ||
      check(alloc_calls == 1, "one allocation")) return 1;
#if defined(EXPECT_LIBC)
  if (check(alloc_domain == LIBC, "libc calloc") ||
      check(seen_caps == 0, "no capability flags")) return 1;
#elif defined(EXPECT_INTERNAL)
  if (check(alloc_domain == CAPS, "capability calloc") ||
      check(seen_caps == (MALLOC_CAP_INTERNAL|MALLOC_CAP_8BIT), "internal 8-bit caps")) return 1;
#elif defined(EXPECT_EXTERNAL)
  if (check(alloc_domain == CAPS, "capability calloc") ||
      check(seen_caps == (MALLOC_CAP_SPIRAM|MALLOC_CAP_8BIT), "SPIRAM 8-bit caps")) return 1;
#elif defined(EXPECT_IRAM_PREFER)
  if (check(alloc_domain == CAPS_PREFER, "preferred IRAM calloc") ||
      check(seen_caps == (MALLOC_CAP_INTERNAL|MALLOC_CAP_IRAM_8BIT), "IRAM preferred caps") ||
      check(seen_caps2 == (MALLOC_CAP_INTERNAL|MALLOC_CAP_8BIT), "fallback internal caps")) return 1;
#elif defined(EXPECT_IRAM_SMALL)
  if (check(alloc_domain == CAPS, "small IRAM allocation uses regular caps") ||
      check(seen_caps == (MALLOC_CAP_INTERNAL|MALLOC_CAP_8BIT), "small internal caps")) return 1;
#endif
  esp_mbedtls_mem_free(ptr);
#if defined(EXPECT_LIBC)
  if (check(free_domain == LIBC, "libc free matches libc calloc")) return 1;
#else
  if (check(free_domain == CAPS, "capability free matches capability calloc")) return 1;
#endif
  if (check(free_calls == 1, "one free")) return 1;

  fail_next = 1;
  ptr = esp_mbedtls_mem_calloc(1, size);
  if (check(ptr == NULL, "allocation failure returns NULL")) return 1;
  esp_mbedtls_mem_free(NULL);
  if (check(free_calls == 2, "NULL free is accepted") ||
#if defined(EXPECT_LIBC)
      check(free_domain == LIBC, "NULL uses libc free")
#else
      check(free_domain == CAPS, "NULL uses capability free")
#endif
     ) return 1;
  return 0;
#endif
}
"""


def source_preimage(patch_text, target=SOURCE, *, expected_lines=42, preimage=""):
    """Rebuild a complete source or sparse preimage from unified diff hunks."""
    lines = patch_text.splitlines()
    target_header = f"+++ b/{target}"
    try:
        index = lines.index(target_header) + 1
    except ValueError as error:
        raise AssertionError(f"patch does not modify {target}") from error
    while index < len(lines) and not lines[index].startswith("@@"):
        index += 1
    original = preimage.splitlines()
    while index < len(lines) and lines[index].startswith("@@"):
        match = re.match(r"@@ -(\d+)(?:,(\d+))? ", lines[index])
        if not match:
            raise AssertionError(f"invalid hunk header for {target}: {lines[index]}")
        old_line = int(match.group(1))
        index += 1
        while index < len(lines) and not lines[index].startswith(("@@", "--- ", "diff --git ")):
            line = lines[index]
            if line.startswith((" ", "-")):
                position = old_line - 1
                while len(original) <= position:
                    original.append("/* sparse preimage */")
                value = line[1:]
                if original[position] != "/* sparse preimage */" and original[position] != value:
                    raise AssertionError(f"overlapping hunks disagree for {target}:{old_line}")
                original[position] = value
                old_line += 1
            elif line.startswith("+") or line.startswith("\\"):
                pass
            else:
                break
            index += 1
    if expected_lines is not None and len(original) != expected_lines:
        raise AssertionError(f"expected {expected_lines} original source lines, reconstructed {len(original)}")
    return "\n".join(original) + "\n"


def extend_preimage(root, relative, earlier, later):
    """Extend sparse fixture context using a subsequent patch's preimage."""
    path = root / relative
    command = ["git", "apply", "--include=" + relative]
    subprocess.run([*command, str(earlier)], cwd=root, check=True, capture_output=True)
    path.write_text(source_preimage(later.read_text(), relative, expected_lines=None,
                                    preimage=path.read_text()))
    subprocess.run([*command, "-R", str(earlier)], cwd=root, check=True, capture_output=True)


@unittest.skipUnless(shutil.which("cc") and shutil.which("nm"),
                     "native C compiler and symbol inspector required")
class EspMbedtlsAllocatorTests(unittest.TestCase):
    def setUp(self):
        self.temporary = tempfile.TemporaryDirectory(prefix="esp-mbedtls-alloc-")
        self.addCleanup(self.temporary.cleanup)
        self.root = Path(self.temporary.name)
        self.source_root = self.root / "component"
        source = self.source_root / SOURCE
        intr_source = self.source_root / INTR_SOURCE
        source.parent.mkdir(parents=True)
        source.write_text(source_preimage(PATCH.read_text()))
        intr_source.parent.mkdir(parents=True)
        intr_source.write_text(source_preimage(INTR_PATCH.read_text(), INTR_SOURCE,
                                              expected_lines=None))
        patch_dir = PATCH.parent
        phy_relative = "components/esp_phy/src/phy_init.c"
        phy_source = self.source_root / phy_relative
        phy_source.parent.mkdir(parents=True)
        phy_patch = (patch_dir / "0003-esp32s3-serialize-wifi-phy-state.patch").read_text()
        rng_patch = (patch_dir / "0008-esp32s3-smp-rng.patch").read_text()
        phy = source_preimage(phy_patch, phy_relative, expected_lines=None)
        phy_source.write_text(source_preimage(rng_patch, phy_relative, expected_lines=None,
                                              preimage=phy))
        rng_relative = "components/esp_hw_support/hw_random.c"
        rng_source = self.source_root / rng_relative
        rng_source.write_text(source_preimage(rng_patch, rng_relative, expected_lines=None))
        originals = [source, intr_source, phy_source, rng_source]
        for name, relative in (
                ("0005-esp32s3-inherit-watchdog-clock.patch", "components/esp_system/port/soc/esp32s3/clk.c"),
                ("0006-esp32s3-inherit-watchdog-user-handoff.patch", "nuttx/esp32s3/include/sdkconfig.h")):
            path = self.source_root / relative
            path.parent.mkdir(parents=True, exist_ok=True)
            patch = ROOT / "upstream/esp-hal-3rdparty/patches" / name
            path.write_text(source_preimage(patch.read_text(), relative, expected_lines=None))
            originals.append(path)
        # The real applicator applies the complete registered series. Preserve
        # the exact pinned WPA headers needed by the AES namespace backport.
        for name, expected_hash in WPA_PREIMAGES.items():
            contents = (WPA_FIXTURE / name).read_bytes()
            self.assertEqual(hashlib.sha256(contents).hexdigest(), expected_hash)
            path = self.source_root / "components/wpa_supplicant/src/crypto" / name
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_bytes(contents)
            originals.append(path)
        for name in ("0009-c23-static-atomic-initializers.patch",
                     "0010-gpio-pair-isr-table-allocator.patch",
                     "0011-ipc-run-local-callbacks-during-boot.patch",
                     "0013-wpa-association-object-pools.patch"):
            patch = (patch_dir / name).read_text()
            for relative in re.findall(r"^\+\+\+ b/(.+)$", patch, re.MULTILINE):
                path = self.source_root / relative
                path.parent.mkdir(parents=True, exist_ok=True)
                path.write_text(source_preimage(patch, relative, expected_lines=None))
                originals.append(path)
        extend_preimage(self.source_root, IPC_SOURCE, IPC_BOOT_PATCH, IPC_WAIT_PATCH)
        extend_preimage(self.source_root, "nuttx/esp32s3/include/sdkconfig.h",
                        patch_dir / "0006-esp32s3-inherit-watchdog-user-handoff.patch",
                        patch_dir / "0014-nuttx-esp32s3-timer-stack-size.patch")
        self.original_sources = {path: path.read_bytes() for path in originals}
        for name, contents in STUBS.items():
            path = self.root / "include" / name
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_text(contents)

        result = subprocess.run(
            [sys.executable, str(APPLICATOR), "--component", "esp-hal-3rdparty",
             "--source", str(self.source_root), "--revision", "fixture",
             "--record", str(self.root / "applied.json")],
            capture_output=True, text=True,
        )
        self.assertEqual(result.returncode, 0, result.stderr)
        self.patched_source = source
        self.patched_intr_source = intr_source

    def compile_and_run(self, name, defines, *, size=1):
        source = self.root / f"{name}.c"
        source.write_text(HARNESS.replace("TEST_SIZE", str(size)))
        executable = self.root / name
        command = ["cc", "-std=c11", "-Wall", "-Wextra", "-Werror",
                   "-I", str(self.root / "include"), "-I", str(self.patched_source.parent),
                   "-Dcalloc=mock_libc_calloc", "-Dfree=mock_libc_free",
                   *[f"-D{define}" for define in defines],
                   str(source), str(self.patched_source), "-o", str(executable)]
        result = subprocess.run(command, capture_output=True, text=True)
        self.assertEqual(result.returncode, 0, result.stderr)
        result = subprocess.run([str(executable)], capture_output=True, text=True)
        self.assertEqual(result.returncode, 0, result.stderr)
        if "CONFIG_MBEDTLS_CUSTOM_MEM_ALLOC" in defines:
            symbols = subprocess.run([shutil.which("nm"), "-g", str(executable)],
                                     capture_output=True, text=True, check=True).stdout
            self.assertNotRegex(symbols, r"esp_mbedtls_mem_(?:calloc|free)")

    def test_default_libc_fallback_uses_matching_free(self):
        self.compile_and_run("default", ["EXPECT_LIBC"])
        self.compile_and_run("zero_options", ["EXPECT_LIBC", "CONFIG_MBEDTLS_EXTERNAL_MEM_ALLOC=0",
                                               "CONFIG_MBEDTLS_IRAM_8BIT_MEM_ALLOC=0"])

    def test_internal_allocator_uses_capability_heap(self):
        self.compile_and_run("internal", ["CONFIG_MBEDTLS_INTERNAL_MEM_ALLOC",
                                           "EXPECT_INTERNAL"])

    def test_external_allocator_uses_spiram_heap(self):
        self.compile_and_run("external", ["CONFIG_MBEDTLS_EXTERNAL_MEM_ALLOC",
                                           "EXPECT_EXTERNAL"])

    def test_iram_symmetric_content_threshold(self):
        base = ["CONFIG_MBEDTLS_IRAM_8BIT_MEM_ALLOC", "CONFIG_MBEDTLS_SSL_MAX_CONTENT_LEN=2048"]
        self.compile_and_run("symmetric_small", [*base, "EXPECT_IRAM_SMALL"], size=2047)
        self.compile_and_run("symmetric_boundary", [*base, "EXPECT_IRAM_PREFER"], size=2048)

    def test_iram_allocator_respects_small_and_asymmetric_thresholds(self):
        base = ["CONFIG_MBEDTLS_IRAM_8BIT_MEM_ALLOC",
                "CONFIG_MBEDTLS_ASYMMETRIC_CONTENT_LEN",
                "CONFIG_MBEDTLS_SSL_IN_CONTENT_LEN=1024",
                "CONFIG_MBEDTLS_SSL_OUT_CONTENT_LEN=2048"]
        self.compile_and_run("iram_small", [*base, "EXPECT_IRAM_SMALL"], size=1023)
        self.compile_and_run("iram_in_boundary", [*base, "EXPECT_IRAM_PREFER"], size=1024)
        self.compile_and_run("iram_out_boundary", [*base, "EXPECT_IRAM_PREFER"], size=2048)
        base[2:4] = ["CONFIG_MBEDTLS_SSL_IN_CONTENT_LEN=2048", "CONFIG_MBEDTLS_SSL_OUT_CONTENT_LEN=1024"]
        self.compile_and_run("iram_lower_out_boundary", [*base, "EXPECT_IRAM_PREFER"], size=1024)

    def test_git_copy_requires_explicit_opt_in_and_exact_clean_revision(self):
        for path, contents in self.original_sources.items():
            path.write_bytes(contents)
        def git(*args):
            return subprocess.check_output(["git", "-C", str(self.source_root), *args], text=True).strip()
        git("init", "-q")
        git("add", ".")
        git("-c", "user.name=Fixture", "-c", "user.email=fixture@example.invalid",
            "commit", "-qm", "fixture")
        revision = git("rev-parse", "HEAD")
        command = [sys.executable, str(APPLICATOR), "--component", "esp-hal-3rdparty",
                   "--source", str(self.source_root), "--record", str(self.root / "git-applied.json")]
        before = self.original_sources
        for args in (["--revision", revision],
                     ["--revision", "wrong", "--build-checkout"]):
            result = subprocess.run([*command, *args], capture_output=True, text=True)
            self.assertNotEqual(result.returncode, 0)
            self.assertEqual({path: path.read_bytes() for path in before}, before)
        self.patched_source.write_text("/* unrecorded edit */\n" + before[self.patched_source].decode())
        result = subprocess.run([*command, "--revision", revision, "--build-checkout"],
                                capture_output=True, text=True)
        self.assertNotEqual(result.returncode, 0)
        self.assertFalse((self.root / "git-applied.json").exists())
        for path, contents in before.items():
            path.write_bytes(contents)
        result = subprocess.run([*command, "--revision", revision, "--build-checkout"],
                                capture_output=True, text=True)
        self.assertEqual(result.returncode, 0, result.stderr)
        for path, contents in before.items():
            self.assertNotEqual(path.read_bytes(), contents)
        self.compile_and_run("git_default", ["EXPECT_LIBC"])

    def test_custom_allocator_configuration_compiles_out_port_functions(self):
        self.compile_and_run("custom", ["CONFIG_MBEDTLS_CUSTOM_MEM_ALLOC"])

    @unittest.skipIf(sys.platform == "win32", "directory symlink control requires Unix")
    def test_context_hal_patching_keeps_external_cache_unchanged(self):
        for path, contents in self.original_sources.items():
            path.write_bytes(contents)
        def git(*args):
            return subprocess.check_output(["git", "-C", str(self.source_root), *args], text=True).strip()
        git("init", "-q")
        git("add", ".")
        git("-c", "user.name=Fixture", "-c", "user.email=fixture@example.invalid",
            "commit", "-qm", "fixture")
        revision = git("rev-parse", "HEAD")
        nuttx = self.root / "nuttx"
        chip = nuttx / "arch/xtensa/src/esp32s3"
        chip.mkdir(parents=True)
        (chip.parent / "chip").symlink_to("esp32s3", target_is_directory=True)
        hal = chip / "esp-hal-3rdparty"
        record = self.root / "context-hal-patches.json"
        command = [str(ROOT / "target/debug/cargo-nxrs"), "--workspace-root", str(ROOT),
                   "patch-esp-hal", "--nuttx", str(nuttx), "--record", str(record)]
        hal.symlink_to(self.source_root, target_is_directory=True)
        result = subprocess.run(command, capture_output=True, text=True)
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("escapes the isolated NuttX build", result.stderr)
        self.assertFalse(record.exists())
        self.assertEqual({path: path.read_bytes() for path in self.original_sources}, self.original_sources)
        hal.unlink()
        shutil.copytree(self.source_root, hal)
        result = subprocess.run(command, capture_output=True, text=True)
        self.assertEqual(result.returncode, 0, result.stderr)
        evidence = json.loads(record.read_text())
        series = json.loads((ROOT / "upstream/build-patches.json").read_text())["esp-hal-3rdparty"]
        self.assertEqual(evidence["upstream_revision"], revision)
        self.assertEqual([entry["name"] for entry in evidence["patches"]], series["patches"])
        self.assertNotIn("ATOMIC_VAR_INIT", (hal / "components/esp_hw_support/esp_gpio_reserve.c").read_text())
        self.assertEqual({path: path.read_bytes() for path in self.original_sources}, self.original_sources)
        patched = {path.relative_to(self.source_root): (hal / path.relative_to(self.source_root)).read_bytes()
                   for path in self.original_sources}
        result = subprocess.run(command, capture_output=True, text=True)
        self.assertNotEqual(result.returncode, 0)
        self.assertEqual({path: (hal / path).read_bytes() for path in patched}, patched)
        self.assertEqual(json.loads(record.read_text()), evidence)


@unittest.skipUnless(shutil.which("cc"), "native C compiler required")
class EspIpcWaitTests(unittest.TestCase):
    def test_interrupted_waits_preserve_request_and_acknowledgement(self):
        with tempfile.TemporaryDirectory(prefix="esp-ipc-wait-") as tmp:
            root = Path(tmp)
            path = root / IPC_SOURCE
            path.parent.mkdir(parents=True)
            # The new patch carries the complete pinned worker and sender
            # functions after the existing boot-local patch, as diff context.
            before = source_preimage(IPC_WAIT_PATCH.read_text(), IPC_SOURCE,
                                     expected_lines=None)
            path.write_text(before)
            subprocess.run(["git", "apply", str(IPC_WAIT_PATCH)], cwd=root,
                           check=True, capture_output=True)
            fixture = Path(__file__).with_name("esp-ipc-wait.c").read_text()
            for fixed, source in ((False, before), (True, path.read_text())):
                routines = ""
                for signature in ("static int ipc_task(", "static esp_err_t esp_ipc_call_and_wait("):
                    begin = source.index(signature)
                    end = source.index("\n}\n", begin) + 3
                    routines += source[begin:end] + "\n"
                unit = root / "ipc.c"
                unit.write_text(fixture.replace("/* FUNCTIONS */", routines))
                for cancellation in (False, True):
                    binary = root / "ipc"
                    command = ["cc", "-std=c11", "-Wall", "-Wextra", "-Werror",
                               "-Wno-unused-parameter", "-Wno-unused-function"]
                    if cancellation:
                        command += ["-DCONFIG_CANCELLATION_POINTS=1"]
                    subprocess.run([*command, str(unit), "-o", str(binary)], check=True,
                                   capture_output=True)
                    for case in ("mutex", "mutex-error", "ack", "notify", "cancel", "ordering"):
                        with self.subTest(fixed=fixed, cancellation=cancellation, case=case):
                            result = subprocess.run([str(binary), case], capture_output=True,
                                                    text=True, timeout=5)
                            expected = 0 if fixed or case == "ordering" else 1
                            self.assertEqual(result.returncode, expected, result.stderr)


if __name__ == "__main__":
    unittest.main()
