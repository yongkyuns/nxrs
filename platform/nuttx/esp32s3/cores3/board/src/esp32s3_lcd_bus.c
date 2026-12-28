/* SPDX-License-Identifier: Apache-2.0 */

#include <nuttx/arch.h>
#include <nuttx/i2c/i2c_master.h>
#ifdef CONFIG_ESP32S3_M5_CORES3_TOUCH
#  include <nuttx/input/ft5x06.h>
#endif
#include <nuttx/spi/spi.h>
#include <nuttx/spi/spi_transfer.h>
#include <errno.h>
#ifdef CONFIG_ESP32S3_M5_CORES3_SD
#  include <nuttx/mmcsd.h>
#  include <nuttx/signal.h>
#  include <nuttx/fs/fs.h>
#  include <syslog.h>
#endif

#include "espressif/esp_gpio.h"
#include "esp32s3_i2c.h"
#include "esp32s3_spi.h"
#include "cores3_i2c.h"

#define LCD_DC        35
#define LCD_CS        3
#define SD_CS         4
#define AW9523_ADDR   0x58
#define AXP2101_ADDR  0x34
#define LCD_RESET     (1 << 1) /* AW9523 P1_1 */
#define LCD_BACKLIGHT (1 << 7) /* AXP2101 DLDO1 */
#define SD_POWER      (1 << 3) /* AXP2101 ALDO4 */
#define SD_VOLTAGE    0x95
#define SD_3V3        28       /* 0.5 V + 28 * 0.1 V */


uint8_t esp32s3_spi2_status(struct spi_dev_s *dev, uint32_t devid)
{
#ifdef CONFIG_ESP32S3_M5_CORES3_SD
  /* Card detect is on the board expander. Let MMCSD probe the card
   * directly without acquiring I2C from a SPI bus status callback. */

  if (devid == SPIDEV_MMCSD(0))
    {
      return SPI_STATUS_PRESENT;
    }
#endif
  return devid == SPIDEV_DISPLAY(0) ? SPI_STATUS_PRESENT : 0;
}

#ifdef CONFIG_ESP32S3_SPI_UDCS
/* SPI2's lock serializes both devices. Keep the SD MISO pin as an input until
 * the MMCSD driver has sent its trailing release clocks and unlocked the bus.
 * The next LCD selection can then safely drive the same pin as D/C. */

void esp32s3_spi2_select(struct spi_dev_s *dev, uint32_t devid, bool selected)
{
  static bool lcd_drives_dc;

  if (devid == SPIDEV_DISPLAY(0))
    {
      esp_gpiowrite(SD_CS, true);
      if (selected && !lcd_drives_dc)
        {
          /* SPI_TRANSFER may reselect after setting command/data. Only
           * change direction on the first selection after SD use. */

          esp_gpiowrite(LCD_DC, true);
          esp_configgpio(LCD_DC, OUTPUT);
          lcd_drives_dc = true;
        }

      esp_gpiowrite(LCD_CS, !selected);
    }
  else if (devid == SPIDEV_MMCSD(0))
    {
      esp_gpiowrite(LCD_CS, true);
      if (lcd_drives_dc)
        {
          esp_configgpio(LCD_DC, INPUT | PULLUP);
          lcd_drives_dc = false;
        }

      esp_gpiowrite(SD_CS, !selected);
    }
}
#endif

int esp32s3_spi2_cmddata(struct spi_dev_s *dev, uint32_t devid, bool command)
{
  if (devid != SPIDEV_DISPLAY(0))
    {
      return -ENODEV;
    }

  esp_gpiowrite(LCD_DC, !command);
  return OK;
}

#ifdef CONFIG_ESP32S3_M5_CORES3_SD
static int cores3_sd_power_cycle(struct i2c_master_s *i2c)
{
  struct i2c_config_s config =
  {
    .frequency = I2C_SPEED_STANDARD,
    .address = AXP2101_ADDR,
    .addrlen = 7,
  };
  uint8_t reg = 0x90;
  uint8_t enabled;
  int ret;

  /* The PMIC retains card power across a processor reset. The board has
   * 10 kΩ pull-ups on all three SPI signals to the unswitched 3.3 V rail.
   * An input on MISO alone does not prevent power through the card's
   * signal pins. First deselect a powered card and clock it to release DO.
   */

  esp_gpiowrite(SD_CS, true);
  esp_configgpio(SD_CS, OUTPUT);
  esp_configgpio(LCD_DC, INPUT);
  esp_gpiowrite(CONFIG_ESP32S3_SPI2_CLKPIN, false);
  esp_configgpio(CONFIG_ESP32S3_SPI2_CLKPIN, OUTPUT);
  ret = i2c_writeread(i2c, &config, &reg, 1, &enabled, 1);
  if (ret < 0 || (enabled & SD_POWER) != 0)
    {
      esp_gpiowrite(CONFIG_ESP32S3_SPI2_MOSIPIN, true);
      esp_configgpio(CONFIG_ESP32S3_SPI2_MOSIPIN, OUTPUT);
      for (int i = 0; i < 8; i++)
        {
          up_udelay(2);
          esp_gpiowrite(CONFIG_ESP32S3_SPI2_CLKPIN, true);
          up_udelay(2);
          esp_gpiowrite(CONFIG_ESP32S3_SPI2_CLKPIN, false);
        }
    }

  if (ret < 0)
    {
      return ret;
    }

  /* SD Physical Layer 6.4.1.5 requires VDD below 0.5 V for at least
   * 1 ms. Hold every signal low during the power-off interval, including
   * the shared LCD D/C and MISO pin after the card has released it.
   */

  esp_gpiowrite(CONFIG_ESP32S3_SPI2_MOSIPIN, false);
  esp_configgpio(CONFIG_ESP32S3_SPI2_MOSIPIN, OUTPUT);
  esp_gpiowrite(LCD_DC, false);
  esp_configgpio(LCD_DC, OUTPUT);

  ret = cores3_set_bits(i2c, AXP2101_ADDR, 0x90, SD_POWER, 0);
  if (ret >= 0)
    {
      esp_gpiowrite(SD_CS, false);
      ret = nxsig_usleep(50000);
    }

  if (ret >= 0)
    {
      ret = cores3_set_bits(i2c, AXP2101_ADDR, SD_VOLTAGE, 0x1f, SD_3V3);
    }

  if (ret >= 0)
    {
      ret = cores3_set_bits(i2c, AXP2101_ADDR, 0x90, SD_POWER, SD_POWER);
    }

  if (ret >= 0)
    {
      /* Allow up to 35 ms for the supply ramp and at least 1 ms of
       * stable power before clocking the card.
       */

      ret = nxsig_usleep(40000);
    }

  /* Restore MISO to input before the controller starts clocking. */

  esp_gpiowrite(SD_CS, true);
  esp_configgpio(LCD_DC, INPUT | PULLUP);
  return ret;
}
#endif

int cores3_lcd_bus_initialize(void)
{
  struct i2c_master_s *i2c = esp32s3_i2cbus_initialize(0);
  struct spi_dev_s *spi = NULL;
  int ret;
#ifdef CONFIG_ESP32S3_M5_CORES3_SD
  int sd;
#endif

  if (i2c == NULL)
    {
      return -ENODEV;
    }

  /* Prevent the SD slot from driving GPIO35 while the LCD owns that pin. */

  esp_gpiowrite(LCD_CS, true);
  esp_configgpio(LCD_CS, OUTPUT | PULLUP);
#ifdef CONFIG_ESP32S3_M5_CORES3_SD
  sd = cores3_sd_power_cycle(i2c);
#endif
  esp_gpiowrite(SD_CS, true);
  esp_configgpio(SD_CS, OUTPUT | PULLUP);
#ifndef CONFIG_ESP32S3_M5_CORES3_SD
  esp_gpiowrite(LCD_DC, true);
  esp_configgpio(LCD_DC, OUTPUT);
#endif

  /* Keep the backlight off while pulsing the external active-low reset.
   * Preserve the other power rails and expander outputs.
   */

  ret = cores3_set_bits(i2c, AXP2101_ADDR, 0x90, LCD_BACKLIGHT, 0);
  if (ret < 0)
    {
      goto out;
    }

  ret = cores3_set_bits(i2c, AW9523_ADDR, 0x03, LCD_RESET, 0);
  if (ret < 0)
    {
      goto out;
    }

  ret = cores3_set_bits(i2c, AW9523_ADDR, 0x13, LCD_RESET, LCD_RESET);
  if (ret < 0)
    {
      goto out;
    }

  ret = cores3_set_bits(i2c, AW9523_ADDR, 0x05, LCD_RESET, 0);
  if (ret < 0)
    {
      goto out;
    }

  up_mdelay(10);
  ret = cores3_set_bits(i2c, AW9523_ADDR, 0x03, LCD_RESET, LCD_RESET);
  if (ret < 0)
    {
      goto out;
    }

  up_mdelay(120);
  spi = esp32s3_spibus_initialize(ESP32S3_SPI2);
  if (spi == NULL)
    {
      ret = -ENODEV;
      goto out;
    }

  /* 2.6 V is within the CoreS3 panel backlight supply range. */

  ret = cores3_set_bits(i2c, AXP2101_ADDR, 0x99, 0x1f, 21);
  if (ret >= 0)
    {
      ret = cores3_set_bits(i2c, AXP2101_ADDR, 0x90, LCD_BACKLIGHT, LCD_BACKLIGHT);
    }

  if (ret >= 0)
    {
      ret = spi_register(spi, ESP32S3_SPI2);
    }

#ifdef CONFIG_ESP32S3_M5_CORES3_SD
  if (ret >= 0)
    {
      /* The registered LCD and MMCSD slot share the permanent bus instance.
       * Never format removable media or fail display registration for an
       * absent or unmountable card. */

      if (sd >= 0)
        {
          sd = mmcsd_spislotinitialize(0, 0, spi);
        }

      if (sd >= 0)
        {
          sd = nx_mount("/dev/mmcsd0", "/mnt/sdcard", "vfat", 0, NULL);
        }

      if (sd < 0)
        {
          syslog(LOG_WARNING, "CoreS3 microSD unavailable: %d\n", sd);
        }
      else
        {
          syslog(LOG_INFO, "CoreS3 microSD mounted at /mnt/sdcard\n");
        }
    }
#endif

  if (ret < 0)
    {
      cores3_set_bits(i2c, AXP2101_ADDR, 0x90, LCD_BACKLIGHT, 0);
      esp32s3_spibus_uninitialize(spi);
    }

out:
  esp32s3_i2cbus_uninitialize(i2c);
  return ret;
}

#ifdef CONFIG_ESP32S3_M5_CORES3_TOUCH

int cores3_touch_initialize(void)
{
  const uint8_t reset = 1 << 0; /* AW9523 P0_0 */
  static const struct ft5x06_config_s config =
  {
    .lower = { .xres = 320, .yres = 240, .maxpoint = 1 },
    .address = 0x38,
    .frequency = I2C_SPEED_FAST,
  };
  struct i2c_master_s *i2c = esp32s3_i2cbus_initialize(0);
  int ret;

  if (i2c == NULL)
    {
      return -ENODEV;
    }

  ret = cores3_set_bits(i2c, AW9523_ADDR, 0x02, reset, 0);
  if (ret >= 0)
    {
      ret = cores3_set_bits(i2c, AW9523_ADDR, 0x04, reset, 0);
    }

  if (ret >= 0)
    {
      up_mdelay(5);
      ret = cores3_set_bits(i2c, AW9523_ADDR, 0x02, reset, reset);
    }

  if (ret >= 0)
    {
      up_mdelay(50);
      ret = ft5x06_register(i2c, &config, 0);
    }

  if (ret < 0)
    {
      esp32s3_i2cbus_uninitialize(i2c);
    }

  return ret;
}
#endif
