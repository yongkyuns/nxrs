/* SPDX-License-Identifier: Apache-2.0 */
/* CoreS3 K128 microphone board wiring. NuttX owns the audio/DMA driver. */

#include <nuttx/config.h>
#include <nuttx/signal.h>
#include <nuttx/audio/audio.h>
#include <nuttx/audio/es7210.h>
#include <nuttx/audio/i2s.h>
#include <nuttx/i2c/i2c_master.h>
#include <stdbool.h>
#include <stdint.h>
#include <errno.h>
#include <syslog.h>

#include "esp32s3_i2c.h"
#include "espressif/esp_i2s.h"

#if CONFIG_ESP32S3_I2C0_SDAPIN != 12 || \
    CONFIG_ESP32S3_I2C0_SCLPIN != 11 || \
    CONFIG_ESPRESSIF_I2S0_MCLKPIN != 0 || \
    CONFIG_ESPRESSIF_I2S0_BCLKPIN != 34 || \
    CONFIG_ESPRESSIF_I2S0_WSPIN != 33 || \
    CONFIG_ESPRESSIF_I2S0_DINPIN != 14
#  error "CoreS3 microphone pins do not match the K128 board"
#endif

#if !defined(CONFIG_ESPRESSIF_I2S0_RX) || \
    !defined(CONFIG_ESPRESSIF_I2S0_MCLK) || \
    !defined(CONFIG_ESPRESSIF_I2S0_ROLE_MASTER) || \
    defined(CONFIG_ESPRESSIF_I2S0_TX)
#  error "CoreS3 microphone requires RX-only I2S0 master with MCLK"
#endif

#define PMIC_ADDR       0x34
#define CODEC_ADDR      0x40
#define LDO_ENABLE      0x90
#define ALDO2_VOLTAGE   0x93
#define ALDO2_ENABLE    0x02
#define ALDO2_MASK      0x1f
#define ALDO2_3V3       28

static int read_reg(struct i2c_master_s *bus, uint8_t address,
                    uint8_t reg, uint8_t *value)
{
  const struct i2c_config_s config =
    {
      .frequency = I2C_SPEED_STANDARD,
      .address = address,
      .addrlen = 7,
    };

  return i2c_writeread(bus, &config, &reg, 1, value, 1);
}

static int update_bits(struct i2c_master_s *bus, uint8_t reg,
                       uint8_t mask, uint8_t bits)
{
  const struct i2c_config_s config =
    {
      .frequency = I2C_SPEED_STANDARD,
      .address = PMIC_ADDR,
      .addrlen = 7,
    };
  uint8_t data[2] = {reg, 0};
  int ret = read_reg(bus, PMIC_ADDR, reg, &data[1]);

  if (ret < 0)
    {
      return ret;
    }

  uint8_t next = (data[1] & ~mask) | (bits & mask);
  if (next == data[1])
    {
      return 0;
    }

  data[1] = next;
  return i2c_write(bus, &config, data, sizeof(data));
}

int cores3_microphone_initialize(void)
{
  /* Boot-thread-only entry. Cache failure as well as success: the pinned
   * I2S/ES7210 drivers do not provide a board-level destruction API.
   * A failed native registration must not allocate another driver on retry.
   */

  static bool attempted;
  static int result = -EINPROGRESS;
  const struct es7210_lower_s lower =
    {
      .frequency = I2C_SPEED_STANDARD,
      .address = CODEC_ADDR,
    };
  struct audio_lowerhalf_s *codec = NULL;
  struct i2c_master_s *bus;
  struct i2s_dev_s *i2s;
  uint8_t enabled;
  uint8_t voltage;
  uint8_t probe;
  bool changed = false;
  int ret;

  if (attempted)
    {
      return result;
    }

  attempted = true;
  bus = esp32s3_i2cbus_initialize(0);
  if (bus == NULL)
    {
      result = -ENODEV;
      return result;
    }

  ret = read_reg(bus, PMIC_ADDR, LDO_ENABLE, &enabled);
  if (ret < 0)
    {
      goto failed;
    }

  ret = read_reg(bus, PMIC_ADDR, ALDO2_VOLTAGE, &voltage);
  if (ret < 0)
    {
      goto failed;
    }

  if ((enabled & ALDO2_ENABLE) != 0)
    {
      /* Do not change the voltage of a rail already used by another owner. */

      if ((voltage & ALDO2_MASK) != ALDO2_3V3)
        {
          ret = -EINVAL;
          goto failed;
        }
    }
  else
    {
      /* ALDO2 feeds VDDA_3V3, including the ES7210. AW9523 P0_2 controls
       * the speaker, not the microphone. Leave it and all other rails alone.
       * A failed I2C write may still have reached the PMIC: mark first.
       */

      changed = true;
      ret = update_bits(bus, ALDO2_VOLTAGE, ALDO2_MASK, ALDO2_3V3);
      if (ret < 0)
        {
          goto failed;
        }

      ret = update_bits(bus, LDO_ENABLE, ALDO2_ENABLE, ALDO2_ENABLE);
      if (ret < 0)
        {
          goto failed;
        }
    }

  ret = nxsig_usleep(10000);
  if (ret < 0)
    {
      goto failed;
    }

  /* Upstream es7210_initialize() defers I2C access until recording starts.
   * Check address acknowledgement here; this is not a chip-ID or PCM test.
   */

  ret = read_reg(bus, CODEC_ADDR, 0x00, &probe);
  if (ret < 0)
    {
      goto failed;
    }

  i2s = esp_i2sbus_initialize(0);
  if (i2s == NULL)
    {
      ret = -ENODEV;
      goto failed;
    }

  codec = es7210_initialize(bus, i2s, &lower);
  if (codec == NULL)
    {
      ret = -ENOMEM;
      goto failed;
    }

  ret = audio_register("pcm_in0", codec);
  if (ret < 0)
    {
      goto failed;
    }

  /* Registered native drivers retain bus references for the boot lifetime.
   * Recording is explicit; registration itself does not start a session.
   */

  result = 0;
  return result;

failed:
  if (changed)
    {
      int restore = update_bits(bus, LDO_ENABLE, ALDO2_ENABLE, 0);
      if (restore >= 0)
        {
          restore = update_bits(bus, ALDO2_VOLTAGE, ALDO2_MASK, voltage);
        }

      if (restore < 0)
        {
          syslog(LOG_ERR, "CoreS3 microphone rail restore failed: %d\n",
                 restore);
        }
    }

  /* Once allocated, the codec retains the I2C pointer even if registration
   * failed. Keep that reference rather than creating a dangling pointer.
   * These boot-lifetime native objects are reclaimed only by reset.
   */

  if (codec == NULL)
    {
      esp32s3_i2cbus_uninitialize(bus);
    }

  result = ret;
  return result;
}
