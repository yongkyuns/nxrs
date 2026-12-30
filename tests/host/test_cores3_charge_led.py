"""CoreS3 charge-indicator ownership and I2C failure checks (host fixture)."""
from pathlib import Path
import os
import shlex
import subprocess
import tempfile
import unittest

ROOT = Path(__file__).resolve().parents[2]
SOURCE = ROOT / 'platform/nuttx/esp32s3/cores3/board/src/esp32s3_red_led.c'
HEADER = r'''
#ifndef FIXTURE_H
#define FIXTURE_H
#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>
#define I2C_SPEED_STANDARD 100000
#define LOG_ERR 3
#define NXMUTEX_INITIALIZER 0
#define ULEDIOC_SUPPORTED 1
#define ULEDIOC_SETLED 2
#define ULEDIOC_SETALL 3
struct i2c_master_s { int unused; };
struct i2c_config_s { uint32_t frequency; uint16_t address; uint8_t addrlen; };
struct file { int unused; };
struct file_operations {
  int (*open)(struct file *);
  int (*close)(struct file *);
  int (*ioctl)(struct file *, int, unsigned long);
};
struct userled_s { uint8_t ul_led; bool ul_on; };
typedef uint32_t userled_set_t;
typedef int mutex_t;
int nxmutex_lock(mutex_t *);
int nxmutex_unlock(mutex_t *);
int i2c_writeread(struct i2c_master_s *, const struct i2c_config_s *,
                  const uint8_t *, int, uint8_t *, int);
int i2c_write(struct i2c_master_s *, const struct i2c_config_s *, const uint8_t *, int);
struct i2c_master_s *esp32s3_i2cbus_initialize(int);
int esp32s3_i2cbus_uninitialize(struct i2c_master_s *);
int register_driver(const char *, const struct file_operations *, int, void *);
void syslog(int, const char *, ...);
#endif
'''
HARNESS = r'''
#include "fixture.h"
#include <assert.h>
#include <errno.h>
#include <string.h>
static struct i2c_master_s bus;
static const struct file_operations *ops;
static uint8_t indicator = 0x89;
static int fail_write, logs;
int cores3_red_led_initialize(void);
struct i2c_master_s *esp32s3_i2cbus_initialize(int port) { assert(port == 0); return &bus; }
int esp32s3_i2cbus_uninitialize(struct i2c_master_s *p) { assert(p == &bus); return 0; }
int nxmutex_lock(mutex_t *m) { assert(!*m); *m = 1; return 0; }
int nxmutex_unlock(mutex_t *m) { assert(*m); *m = 0; return 0; }
int i2c_writeread(struct i2c_master_s *p, const struct i2c_config_s *c,
                  const uint8_t *w, int nw, uint8_t *r, int nr) {
  assert(p == &bus && c->address == 0x34 && nw == 1 && nr == 1 && *w == 0x69);
  *r = indicator; return 0;
}
int i2c_write(struct i2c_master_s *p, const struct i2c_config_s *c,
              const uint8_t *w, int n) {
  assert(p == &bus && c->address == 0x34 && n == 2 && w[0] == 0x69);
  if (fail_write) return -EIO;
  indicator = w[1]; return 0;
}
int register_driver(const char *name, const struct file_operations *f, int mode, void *private) {
  assert(!strcmp(name, "/dev/userleds")); ops = f; return 0;
}
void syslog(int priority, const char *fmt, ...) { assert(priority == LOG_ERR); ++logs; }
int main(void) {
  struct file f;
  userled_set_t supported = 0;
  struct userled_s on = { .ul_led = 0, .ul_on = true };
  assert(cores3_red_led_initialize() == 0);
  assert(ops->open(&f) == 0 && ops->open(&f) == -EBUSY);
  assert(ops->ioctl(&f, ULEDIOC_SUPPORTED, (unsigned long)&supported) == 0 && supported == 1);
  assert(ops->ioctl(&f, ULEDIOC_SETLED, (unsigned long)&on) == 0 && indicator == 0xbd);
  assert(ops->ioctl(&f, ULEDIOC_SETALL, 0) == 0 && indicator == 0x8d);
  assert(ops->close(&f) == 0 && indicator == 0x89 && logs == 0);
  assert(ops->open(&f) == 0);
  assert(ops->ioctl(&f, ULEDIOC_SETLED, (unsigned long)&on) == 0);
  fail_write = 1;
  assert(ops->ioctl(&f, ULEDIOC_SETALL, 0) == -EIO);
  assert(ops->close(&f) == 0 && logs == 1);
  assert(ops->open(&f) == -EBUSY);
  return 0;
}
'''


class CoreS3ChargeLedTests(unittest.TestCase):
    def test_control_restore_and_failed_close_quarantine(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            (root / 'fixture.h').write_text(HEADER)
            (root / 'main.c').write_text(HARNESS)
            for name in ('nuttx/config.h', 'nuttx/fs/fs.h', 'nuttx/i2c/i2c_master.h',
                         'nuttx/leds/userled.h', 'nuttx/mutex.h', 'esp32s3_i2c.h', 'syslog.h'):
                path = root / name
                path.parent.mkdir(parents=True, exist_ok=True)
                path.write_text('#include "fixture.h"\n')
            executable = root / 'test'
            subprocess.run([*shlex.split(os.environ.get('CC', 'cc')), '-std=c11',
                            '-I', str(root), str(SOURCE), str(root / 'main.c'),
                            '-o', str(executable)], check=True)
            subprocess.run([str(executable)], check=True)
