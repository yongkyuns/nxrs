"""Run the patched driver with injected SDK/lock state; not hardware proof."""
import hashlib
import os
from pathlib import Path
import re
import runpy
import shutil
import subprocess
import tempfile
import unittest

from test_esp_mbedtls_allocators import source_preimage

ROOT = Path(__file__).resolve().parents[2]
SOURCE = 'arch/xtensa/src/esp32s3/esp32s3_rng.c'
PATCH = ROOT/'upstream/nuttx/patches/0093-esp32s3-guard-rf-entropy.patch'
BLE_PATCH = ROOT/'upstream/nuttx/patches/0130-esp32s3-ble-guarded-entropy.patch'
COEX_PATCH = ROOT/'upstream/nuttx/patches/0177-esp32s3-guard-entropy-across-radio-reconnects.patch'
ADAPTER = 'arch/xtensa/src/esp32s3/esp32s3_wifi_adapter.c'
PHY = 'components/esp_phy/src/phy_init.c'
PHY_PATCH = ROOT/'upstream/esp-hal-3rdparty/patches/0003-esp32s3-serialize-wifi-phy-state.patch'
SDK_RNG_PATCH = ROOT/'upstream/esp-hal-3rdparty/patches/0008-esp32s3-smp-rng.patch'


def function(source, name):
    match = re.search(r'(?:static )?(?:ssize_t|void) ' + name +
                      r'\([^;{}]*\)\n\{.*?\n\}', source, re.S)
    if not match:
        raise AssertionError('missing complete driver function: ' + name)
    return match.group()


HARNESS = r'''
#include <assert.h>
#include <errno.h>
#include <fcntl.h>
#include <stdint.h>
#include <stdbool.h>
#include <string.h>
#include <sys/types.h>
#define MIN(a,b) ((a) < (b) ? (a) : (b))
#define OK 0
#define PHY_MODEM_WIFI 1
#define PHY_MODEM_BT 2
#ifdef CONFIG_ESPRESSIF_WIFI
# define TEST_WIFI PHY_MODEM_WIFI
#else
# define TEST_WIFI 0
#endif
#ifdef CONFIG_ESPRESSIF_BLE
# define TEST_BT PHY_MODEM_BT
#else
# define TEST_BT 0
#endif
#define CONFIG_IDF_TARGET_ESP32S3 1
#define CONFIG_ESP_PHY_DISABLE_PLL_TRACK 1
#define PHY_INIT_MODEM_CLOCK_REQUIRED_BITS 0
struct file { int f_oflags; };
typedef int mutex_t;
typedef mutex_t *_lock_t;
typedef unsigned esp_phy_modem_t;
static struct rng_dev_s { mutex_t rd_lock; } g_rngdev;
static mutex_t phy_mutex;
static _lock_t s_phy_access_lock;
static bool s_is_phy_calibrated;
static unsigned wifi_bit, power_updates;
static int initialized, busy, held, raw_held, radio, guard;
static unsigned tries, blocks, samples, releases;
static _lock_t phy_get_lock(void) { return initialized ? &phy_mutex : NULL; }
static void _lock_acquire(_lock_t *lock)
{ assert(!held); *lock = &phy_mutex; initialized = 1; held = 1; }
static int _lock_try_acquire(_lock_t *lock)
{
  assert(*lock == &phy_mutex); tries++;
  if (busy || held) return -EAGAIN;
  held = 1; return 0;
}
static void _lock_release(_lock_t *lock)
{ assert(*lock == &phy_mutex && held); held = 0; releases++; }
static unsigned phy_get_modem_flag(void) { assert(held); return radio; }
static int nxmutex_lock(mutex_t *lock)
{ assert(lock == &g_rngdev.rd_lock); blocks++; if (busy) return -EINTR; raw_held = 1; return 0; }
static int nxmutex_trylock(mutex_t *lock)
{ assert(lock == &g_rngdev.rd_lock); tries++; if (busy) return -EAGAIN; raw_held = 1; return 0; }
static int nxmutex_unlock(mutex_t *lock)
{ assert(lock == &g_rngdev.rd_lock && raw_held); raw_held = 0; releases++; return 0; }
static uint32_t esp_random(void) { samples++; return 0x33333333; }
static void esp_phy_common_clock_enable(void) { assert(held); }
static void esp_phy_common_clock_disable(void) { assert(held); }
static void phy_module_enable(void) { assert(held); }
static void phy_module_disable(void) { assert(held); }
static bool phy_module_has_clock_bits(unsigned bits) { assert(held && !bits); return true; }
static void esp_phy_load_cal_and_init(void) { assert(held); }
static void phy_wakeup_init(void) { assert(held); }
static bool phy_ant_need_update(void) { return false; }
static void phy_ant_update(void) { assert(held); }
static void phy_ant_clr_update_flag(void) { assert(held); }
static void phy_set_modem_flag(unsigned value) { assert(held); radio |= value; }
static void phy_clr_modem_flag(unsigned value) { assert(held); radio &= ~value; }
static void phy_close_rf(void) { assert(held); }
static void phy_xpd_tsens(void) { assert(held); }
static void phy_wifi_enable_set(unsigned value);
static void esp_fill_random(void *bytes, size_t size)
{
  assert(size <= 32);
  if (guard)
    {
      _lock_t lock = phy_get_lock();
      assert(held && (radio & (TEST_WIFI | TEST_BT)) != 0);
      /* Sleep/shutdown cannot acquire the PHY mutex during any sample. */
      assert(_lock_try_acquire(&lock) == -EAGAIN);
    }
  else assert(raw_held);
  for (size_t i = 0; i < size; i++) ((char *)bytes)[i] = 0x33;
  samples += (size + 3) / 4;
}
/* DRIVER */
/* POWER */
static void phy_wifi_enable_set(unsigned value)
{ assert(held); wifi_bit = value; power_updates++; }
int main(void)
{
  struct file device = { .f_oflags = O_NONBLOCK };
  char bytes[65]; memset(bytes, 0x5a, sizeof(bytes));
  busy = 1;
  assert(esp32s3_rng_read(&device, bytes, sizeof(bytes)) == -EAGAIN);
  assert(tries == 1 && blocks == 0 && samples == 0 && bytes[0] == 0x5a);
  assert(esp32s3_rng_read(&device, bytes, 0) == 0 && tries == 1 && !blocks);
  device.f_oflags = 0;
  assert(esp32s3_rng_read(&device, bytes, 1) == -EINTR && blocks == 1);
  busy = 0;
  unsigned sizes[] = { 1, 3, 4, 31, 32, 33, sizeof(bytes) };
  for (unsigned i = 0; i < sizeof(sizes)/sizeof(sizes[0]); i++)
    {
      memset(bytes, 0x5a, sizeof(bytes));
      unsigned count = MIN(sizes[i], 32), before = samples;
      assert(esp32s3_rng_read(&device, bytes, sizes[i]) == count);
      assert(!raw_held && samples - before == (count + 3) / 4);
      for (unsigned j = 0; j < sizeof(bytes); j++) assert(bytes[j] == (j < count ? 0x33 : 0x5a));
    }
  guard = 1; unsigned before = samples; tries = 0;
  assert(esp32s3_trng_read(&device, bytes, 0) == 0 && !tries);
#if (!defined(CONFIG_ESPRESSIF_WIFI) && !defined(CONFIG_ESPRESSIF_BLE)) || defined(CONFIG_ESPRESSIF_AUTO_SLEEP) || defined(CONFIG_PM) || defined(CONFIG_ESP32S3_AUTO_SLEEP)
  assert(esp32s3_trng_read(&device, bytes, 1) == -ENOTSUP);
#else
  assert(esp32s3_trng_read(&device, bytes, 1) == -EAGAIN && !tries);
  initialized = 1; busy = 1;
  assert(esp32s3_trng_read(&device, bytes, 1) == -EAGAIN && !held);
  busy = 0;
  for (radio = 0; radio <= (PHY_MODEM_WIFI | PHY_MODEM_BT); radio++)
    {
      unsigned count = samples;
      bool active = (radio & (TEST_WIFI | TEST_BT)) != 0;
      memset(bytes, 0x5a, sizeof(bytes));
      assert(esp32s3_trng_read(&device, bytes, sizeof(bytes)) == (active ? 32 : -EAGAIN));
      assert(samples == count + (active ? 8 : 0) && !held);
      assert(bytes[31] == (active ? 0x33 : 0x5a) && bytes[32] == 0x5a);
    }
  radio = 0;
  assert(esp32s3_trng_read(&device, bytes, 1) == -EAGAIN);
#ifdef CONFIG_ESPRESSIF_WIFI
  esp_phy_enable_wrapper();
  assert(radio == PHY_MODEM_WIFI && wifi_bit == 1 && power_updates == 1 && !held);
#ifdef CONFIG_ESPRESSIF_BLE
  radio |= PHY_MODEM_BT;
#endif
  esp_phy_disable_wrapper();
  assert(radio == TEST_BT && !wifi_bit && power_updates == 2 && !held);
#ifdef CONFIG_ESPRESSIF_BLE
  assert(esp32s3_trng_read(&device, bytes, 1) == 1 && !held);
#endif
#endif
  before = samples;
#endif
  assert(samples == before && !held && !raw_held && releases);
  return 0;
}
'''


class EspRngTests(unittest.TestCase):
    def test_applied_driver_bounds_reads_and_holds_the_active_source(self):
        compiler = shutil.which('cc')
        if not compiler:
            self.skipTest('native C compiler required')
        series = runpy.run_path(str(ROOT/'tools/apply-nuttx-patches.py'))['SERIES']
        for patch in (PATCH, BLE_PATCH, COEX_PATCH):
            self.assertIn(patch.name, series['nuttx'])
        self.assertIn(PHY_PATCH.name, series['esp-hal-3rdparty'])
        with tempfile.TemporaryDirectory(prefix='nxrs-esp-rng-') as temporary:
            root = Path(temporary)
            source = root/SOURCE
            source.parent.mkdir(parents=True)
            original = source_preimage(PATCH.read_text(), SOURCE, expected_lines=None)
            old_read = function(original, 'esp32s3_rng_read')
            self.assertEqual(hashlib.sha256(old_read.encode()).hexdigest(),
                             '949448c6c147c3760a21adc66465c75f87601ca42f7a295c6d4c8d034c4b7640')
            source.write_text(original)
            adapter = root/ADAPTER
            adapter.write_text(source_preimage(PATCH.read_text(), ADAPTER, expected_lines=None))
            phy = root/PHY
            phy.parent.mkdir(parents=True)
            phy.write_text(source_preimage(PHY_PATCH.read_text(), PHY, expected_lines=None))
            old_power = '\n'.join(function(phy.read_text(), name) for name in ('esp_phy_enable', 'esp_phy_disable'))
            old_power += '\n' + '\n'.join(function(adapter.read_text(), name) for name in
                                          ('esp_phy_enable_wrapper', 'esp_phy_disable_wrapper'))
            subprocess.run(['git', 'apply', str(PATCH), str(PHY_PATCH)], cwd=root, check=True, capture_output=True,
                           env={**os.environ, 'GIT_CEILING_DIRECTORIES': str(root.parent)})
            subprocess.run(['git', 'apply', str(BLE_PATCH)], cwd=root, check=True, capture_output=True,
                           env={**os.environ, 'GIT_CEILING_DIRECTORIES': str(root.parent)})
            wifi_precedence = function(source.read_text(), 'esp32s3_trng_read')
            subprocess.run(['git', 'apply', str(COEX_PATCH)], cwd=root, check=True, capture_output=True,
                           env={**os.environ, 'GIT_CEILING_DIRECTORIES': str(root.parent)})
            patched = source.read_text()
            read = function(patched, 'esp32s3_rng_read')
            trng = function(patched, 'esp32s3_trng_read')
            power = '\n'.join(function(phy.read_text(), name) for name in ('esp_phy_enable', 'esp_phy_disable'))
            power += '\n' + '\n'.join(function(adapter.read_text(), name) for name in
                                      ('esp_phy_enable_wrapper', 'esp_phy_disable_wrapper'))
            early_unlock = trng.replace('  _lock_release(&lock);\n', '').replace(
                '      esp_fill_random(buffer, ret);',
                '      _lock_release(&lock);\n      esp_fill_random(buffer, ret);')
            # The unchanged driver and removed RF/lock guards must fail this witness.
            cases = [(read, trng, ['CONFIG_ESPRESSIF_WIFI'], True),
                     (old_read, trng, ['CONFIG_ESPRESSIF_WIFI'], False),
                     (read, trng.replace('lock == NULL || ', ''), ['CONFIG_ESPRESSIF_WIFI'], False),
                     (read, early_unlock, ['CONFIG_ESPRESSIF_WIFI'], False),
                     (read, trng.replace('!= 0)\n    {\n      ret = MIN', '== 0)\n    {\n      ret = MIN'), ['CONFIG_ESPRESSIF_WIFI'], False)]
            cases.append((read, wifi_precedence, ['CONFIG_ESPRESSIF_WIFI', 'CONFIG_ESPRESSIF_BLE'], False))
            cases += [(read, trng, flags, True) for flags in
                      ([], ['CONFIG_ESPRESSIF_BLE'], ['CONFIG_ESPRESSIF_WIFI', 'CONFIG_ESPRESSIF_BLE', 'CONFIG_SMP'],
                       ['CONFIG_ESPRESSIF_WIFI', 'CONFIG_SMP'],
                       ['CONFIG_ESPRESSIF_WIFI', 'CONFIG_ESPRESSIF_AUTO_SLEEP'],
                       ['CONFIG_ESPRESSIF_WIFI', 'CONFIG_PM'],
                       ['CONFIG_ESPRESSIF_WIFI', 'CONFIG_ESP32S3_AUTO_SLEEP'])]
            cases = [(*case, power) for case in cases]
            cases.append((read, trng, ['CONFIG_ESPRESSIF_WIFI'], False, old_power))
            for index, (reader, entropy, flags, success, transitions) in enumerate(cases):
                with self.subTest(case=index):
                    c = root/'test.c'
                    c.write_text(HARNESS.replace('/* DRIVER */', reader + '\n' + entropy)
                                 .replace('/* POWER */', transitions))
                    binary = root/'test'
                    compiled = subprocess.run([compiler, '-std=c11', '-Wall', '-Wextra', '-Werror',
                                    '-Wno-unused-function', '-Wno-unused-parameter', '-Wno-unused-variable',
                                    '-fsanitize=address,undefined', '-fno-sanitize-recover=all',
                                    '-D__NuttX__', *['-D'+flag for flag in flags], str(c), '-o', str(binary)],
                                              capture_output=True, text=True)
                    self.assertEqual(compiled.returncode, 0, compiled.stderr)
                    result = subprocess.run([str(binary)], capture_output=True, timeout=5,
                                            env={**os.environ, 'ASAN_OPTIONS': 'detect_leaks=0:abort_on_error=1'})
                    self.assertEqual(result.returncode == 0, success, result.stderr.decode())

    def test_sdk_shared_clock_preserves_entropy_interval(self):
        cc = shutil.which('cc')
        if not cc:
            self.skipTest('host C compiler unavailable')
        added = '\n'.join(line[1:] for line in SDK_RNG_PATCH.read_text().splitlines()
                          if line.startswith('+') and not line.startswith('+++'))
        start = added.index('#define RNG_SHARED_RTC_CLOCK')
        end = added.index('#endif', start)
        helper = added[start:end]
        start = added.index('    uint64_t now_rtc;')
        end = added.index('#endif', start)
        decision = added[start:end]
        start = added.index('    s_random_rtc_valid = apb_freq')
        end = added.index('#endif', start)
        store = added[start:end]
        source = r'''
#include <assert.h>
#include <stdbool.h>
#include <stdint.h>

#define DRAM_ATTR
#define APB_CYCLE_WAIT_NUM 1778U
#define RTC_CNTL_CLK_CONF_REG 0
#define RTC_CNTL_ANA_CLK_RTC_SEL 0
static uint64_t readings[2];
static unsigned int index_now, clock_source;
static bool source_switch;
static uint32_t rtc_count_reads;
#define REG_GET_FIELD(reg, field) clock_source

static uint64_t rtc_timer_hal_get_cycle_count(int unused)
{
    rtc_count_reads++;
    assert(index_now < 2);
    uint64_t value = readings[index_now++];
    if (source_switch && index_now == 2) clock_source = 1;
    return value;
}
static void sample(uint64_t a, uint64_t b, unsigned source)
{
    readings[0] = a; readings[1] = b; index_now = 0; clock_source = source;
    source_switch = false;
}
'''
        source += helper + '''
static uint32_t selected_start(uint32_t last_ccount, uint32_t apb_freq,
                               uint32_t cpu_to_apb_freq_ratio)
{
''' + decision + '''
    return last_ccount;
}
static void record_sample(uint32_t apb_freq)
{
''' + store + '''
}
'''
        source += r'''
int main(void)
{
    const uint32_t ccount = 1000;
    const uint32_t wait = 3 * APB_CYCLE_WAIT_NUM;
    const uint32_t before = ccount - wait; /* Also exercises 32-bit wrap. */
    uint32_t apb = 80000000;

    /* No prior hardware draw: wait regardless of RTC value. */
    sample(100, 100, 0);
    assert(selected_start(ccount, apb, 3) == ccount && !rtc_count_reads);
    record_sample(apb);
    assert(s_random_rtc_valid && s_random_last_rtc == 100);

    /* 23 RTC ticks cannot prove the full 22.225 us at the 1 MHz bound.
       The minimum accepted interval of 24 proves at least 23 periods. */
    sample(123, 123, 0);
    assert(selected_start(ccount, apb, 3) == ccount);
    sample(124, 124, 0);
    assert(selected_start(ccount, apb, 3) == before);

    /* A caller on another core may have any local CCOUNT value. */
    sample(125, 126, 0);
    assert(selected_start(17, apb, 3) == (uint32_t)(17 - wait));

    /* Never trust an unsuitable source, frequency, backward clock, or
       unstable pair of RTC snapshots; preserve the full original wait. */
    sample(1000, 1000, 1);
    assert(selected_start(ccount, apb, 3) == ccount);
    sample(1000, 1000, 0);
    assert(selected_start(ccount, 40000000, 3) == ccount);
    sample(99, 99, 0);
    assert(selected_start(ccount, apb, 3) == ccount);
    sample(1000, 1005, 0);
    assert(selected_start(ccount, apb, 3) == ccount);
    sample(1000, 1000, 0);
    source_switch = true;
    assert(selected_start(ccount, apb, 3) == ccount);
    sample(0x100000001ULL, 0xffffffffULL, 0);
    assert(selected_start(ccount, apb, 3) == ccount);

    /* A sample taken while the timebase is invalid cannot authorize
       a future shortcut. */
    sample(1000, 1000, 1);
    record_sample(apb);
    assert(!s_random_rtc_valid);
    sample(2000, 2000, 0);
    assert(selected_start(ccount, apb, 3) == ccount);

    /* Update from the time AFTER the most recent output word; two adjacent
       calls cannot repeatedly use an old timestamp. */
    record_sample(apb);
    sample(2023, 2023, 0);
    assert(selected_start(ccount, apb, 3) == ccount);
    sample(2024, 2024, 0);
    assert(selected_start(ccount, apb, 3) == before);
    sample(2024, 2024, 0);
    record_sample(apb);
    sample(2025, 2025, 0);
    assert(selected_start(ccount, apb, 3) == ccount);
    return 0;
}
'''
        with tempfile.TemporaryDirectory() as tmp:
            path = Path(tmp)
            src, binary = path / 'rng.c', path / 'rng'
            src.write_text(source)
            build = subprocess.run([cc, '-std=c11', '-O2', str(src), '-o', str(binary)],
                                   capture_output=True, text=True)
            self.assertEqual(build.returncode, 0, build.stderr)
            subprocess.run([str(binary)], check=True, timeout=5)
