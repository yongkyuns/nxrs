"""Check the CoreS3 native display mapping against actual BSP operations.

The board sources run against recording host stubs. This checks registration,
controller selection and fixed GPIO use, not NuttX ABI or physical hardware.
"""
from pathlib import Path
import copy
import json
import os
import shutil
import subprocess
import tempfile
import tomllib
import unittest

ROOT = Path(__file__).resolve().parents[2]
BOARD = ROOT / 'platform/cores3/board/src'
MAPPING = ROOT / 'platform/nuttx/resources/esp32s3-m5-cores3.toml'

HEADER = r'''
#include <stdbool.h>
#include <stdint.h>
#include <stddef.h>
#define OK 0
#define OUTPUT 1
#define PULLUP 2
#define I2C_SPEED_STANDARD 100000
#define ESP32S3_SPI2 2
#define SPI_STATUS_PRESENT 1
#define SPIDEV_DISPLAY(n) (1000u + (n))
struct i2c_master_s { int unused; };
struct spi_dev_s { int unused; };
struct i2c_config_s { uint32_t frequency; uint8_t address; uint8_t addrlen; };
struct i2c_master_s *esp32s3_i2cbus_initialize(int port);
void esp32s3_i2cbus_uninitialize(struct i2c_master_s *bus);
int i2c_writeread(struct i2c_master_s *, const struct i2c_config_s *,
                 const uint8_t *, int, uint8_t *, int);
int i2c_write(struct i2c_master_s *, const struct i2c_config_s *, const uint8_t *, int);
struct spi_dev_s *esp32s3_spibus_initialize(int port);
void esp32s3_spibus_uninitialize(struct spi_dev_s *bus);
int spi_register(struct spi_dev_s *bus, int minor);
void esp_gpiowrite(int pin, bool value);
int esp_configgpio(int pin, unsigned config);
void up_mdelay(unsigned milliseconds);
void syslog(int priority, const char *format, ...);
#define LOG_ERR 3
'''

HARNESS = r'''
#include <stdio.h>
#include <assert.h>
#include <errno.h>
static struct i2c_master_s i2c;
static struct spi_dev_s spi;
static int i2c_port = -1, spi_port = -1, registered = -1, last_gpio = -1;
static bool configured[64];
static unsigned errors;
struct i2c_master_s *esp32s3_i2cbus_initialize(int port)
{ i2c_port = port; return &i2c; }
void esp32s3_i2cbus_uninitialize(struct i2c_master_s *bus) {}
int i2c_writeread(struct i2c_master_s *bus, const struct i2c_config_s *config,
                 const uint8_t *write, int writes, uint8_t *read, int reads)
{ for (int n = 0; n < reads; n++) read[n] = 0; return 0; }
int i2c_write(struct i2c_master_s *bus, const struct i2c_config_s *config,
              const uint8_t *data, int length) { return 0; }
struct spi_dev_s *esp32s3_spibus_initialize(int port)
{ spi_port = port; return &spi; }
void esp32s3_spibus_uninitialize(struct spi_dev_s *bus) {}
int spi_register(struct spi_dev_s *bus, int minor)
{ registered = minor; return 0; }
void esp_gpiowrite(int pin, bool value) { last_gpio = pin; }
int esp_configgpio(int pin, unsigned config)
{ assert(pin >= 0 && pin < 64); configured[pin] = true; return 0; }
void up_mdelay(unsigned milliseconds) {}
void syslog(int priority, const char *format, ...) { errors++; }
void board_late_initialize(void);
int esp32s3_spi2_cmddata(struct spi_dev_s *, uint32_t, bool);
int main(void)
{
  board_late_initialize();
  if (registered >= 0)
    {
      assert(esp32s3_spi2_cmddata(&spi, SPIDEV_DISPLAY(0), true) == 0);
      assert(esp32s3_spi2_cmddata(&spi, SPIDEV_DISPLAY(1), true) == -ENODEV);
    }
  printf("{\"i2c\":%d,\"spi\":%d,\"registered\":%d,\"command_gpio\":%d,"
         "\"errors\":%u,\"configured_gpio\":[", i2c_port, spi_port, registered,
         last_gpio, errors);
  bool first = true;
  for (unsigned pin = 0; pin < 64; pin++)
    if (configured[pin]) { printf("%s%u", first ? "" : ",", pin); first = false; }
  puts("]}");
  return 0;
}
'''


def run_board(mapping, *, enabled=True, source=None):
    compiler = shutil.which('cc') or shutil.which('clang') or shutil.which('gcc')
    assert compiler, 'a host C compiler is required'
    with tempfile.TemporaryDirectory() as directory:
        directory = Path(directory)
        for name in ('nuttx/config.h', 'nuttx/board.h', 'nuttx/arch.h',
                     'arch/board/board.h', 'nuttx/fs/fs.h', 'syslog.h',
                     'nuttx/i2c/i2c_master.h', 'nuttx/spi/spi.h',
                     'nuttx/spi/spi_transfer.h', 'espressif/esp_gpio.h',
                     'esp32s3_i2c.h', 'esp32s3_spi.h'):
            path = directory / name
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_text('/* Recording host fixture. */\n')
        defines = dict(mapping['kconfig'])
        defines[mapping['enabled-by']] = 'y' if enabled else 'n'
        (directory / 'nuttx/config.h').write_text(''.join(
            f'#define CONFIG_{name} {1 if value == "y" else value}\n'
            for name, value in defines.items() if value != 'n'))
        (directory / 'fixture.h').write_text(HEADER)
        (directory / 'harness.c').write_text(HARNESS)
        (directory / 'lcd.c').write_text(source or (BOARD / 'esp32s3_lcd_bus.c').read_text())
        binary = directory / ('board.exe' if os.name == 'nt' else 'board')
        subprocess.run([compiler, '-std=c11', '-Wall', '-Werror', '-Wno-unused-parameter',
                        '-I', str(directory), '-include', str(directory / 'fixture.h'),
                        str(BOARD / 'esp32s3_boot.c'), str(directory / 'lcd.c'),
                        str(directory / 'harness.c'), '-o', str(binary)],
                       check=True, capture_output=True, text=True)
        return json.loads(subprocess.check_output([str(binary)], text=True))


def check_mapping(mapping, observed):
    assert observed['errors'] == 0, observed
    assert observed['spi'] == observed['registered'] >= 0, observed
    assert mapping['kind'] == 'spi'
    assert mapping['device'] == f"/dev/spi{observed['registered']}"
    assert sorted(mapping['reserved-pins']) == observed['configured_gpio']
    assert observed['command_gpio'] in mapping['reserved-pins']
    spi, i2c = observed['spi'], observed['i2c']
    assert set(mapping['pin-settings']) == {
        f'ESP32S3_SPI{spi}_CSPIN', f'ESP32S3_SPI{spi}_CLKPIN',
        f'ESP32S3_SPI{spi}_MOSIPIN', f'ESP32S3_I2C{i2c}_SDAPIN',
        f'ESP32S3_I2C{i2c}_SCLPIN',
    }


class NativeDisplayMappingTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.mapping = tomllib.loads(MAPPING.read_text())['native-endpoints']['display']
        cls.observed = run_board(cls.mapping)

    def test_mapping_matches_native_registration_and_pin_operations(self):
        check_mapping(self.mapping, self.observed)

    def test_disabled_registration_performs_no_controller_or_gpio_setup(self):
        observed = run_board(self.mapping, enabled=False)
        self.assertEqual(observed, dict(i2c=-1, spi=-1, registered=-1,
                                       command_gpio=-1, errors=0, configured_gpio=[]))

    def test_mismatched_claims_and_changed_board_behavior_are_rejected(self):
        missing = copy.deepcopy(self.mapping)
        missing['reserved-pins'].remove(4)
        with self.assertRaises(AssertionError):
            check_mapping(missing, self.observed)
        source = (BOARD / 'esp32s3_lcd_bus.c').read_text()
        for before, after in (
                ('#define LCD_DC        35', '#define LCD_DC        34'),
                ('spi_register(spi, ESP32S3_SPI2)', 'spi_register(spi, ESP32S3_SPI2 + 1)')):
            with self.subTest(change=before):
                self.assertEqual(source.count(before), 1)
                observed = run_board(self.mapping, source=source.replace(before, after))
                with self.assertRaises(AssertionError):
                    check_mapping(self.mapping, observed)


if __name__ == '__main__':
    unittest.main()
