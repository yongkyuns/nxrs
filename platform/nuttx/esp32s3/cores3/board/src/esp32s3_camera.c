/* SPDX-License-Identifier: Apache-2.0 */

#include <nuttx/config.h>
#include <nuttx/arch.h>
#include <nuttx/kmalloc.h>
#include <nuttx/signal.h>
#include <nuttx/video/gc0308.h>
#include <nuttx/video/v4l2_cap.h>
#include <errno.h>
#include <syslog.h>
#include "esp32s3_cam.h"
#include "esp32s3_i2c.h"
#include "cores3_i2c.h"

/* CoreS3 schematic: ALDO3 supplies the camera oscillator and I/O, BLDO1
 * supplies AVDD (2.8 V) and BLDO2 supplies DVDD (1.5 V). These rails can be
 * disabled after a cold power-up or when another product last used the PMIC.
 */
#define CAMERA_PMIC_ADDR    0x34
#define CAMERA_LDO_ENABLE   0x90
#define CAMERA_LDO_MASK     0x34
#define CAMERA_VOLTAGE_MASK 0x1f
#define CAMERA_RESET_ADDR   0x58
#define CAMERA_RESET        (1 << 0) /* AW9523 P1_0 */

static int camera_power(struct i2c_master_s *i2c, uint8_t *enabled_here)
{
  const struct i2c_config_s config =
    {
      .frequency = I2C_SPEED_STANDARD,
      .address = CAMERA_PMIC_ADDR,
      .addrlen = 7,
    };
  uint8_t reg = CAMERA_LDO_ENABLE;
  uint8_t enabled;
  int ret = i2c_writeread(i2c, &config, &reg, 1, &enabled, 1);
  if (ret < 0)
    {
      return ret;
    }

  *enabled_here = CAMERA_LDO_MASK & ~enabled;
  /* AXP2101 voltage codes are in 100 mV steps from 0.5 V. */
  ret = cores3_set_bits(i2c, CAMERA_PMIC_ADDR, 0x94, CAMERA_VOLTAGE_MASK, 28);
  if (ret >= 0)
    {
      ret = cores3_set_bits(i2c, CAMERA_PMIC_ADDR, 0x96, CAMERA_VOLTAGE_MASK, 23);
    }
  if (ret >= 0)
    {
      ret = cores3_set_bits(i2c, CAMERA_PMIC_ADDR, 0x97, CAMERA_VOLTAGE_MASK, 10);
    }
  if (ret >= 0)
    {
      ret = cores3_set_bits(i2c, CAMERA_PMIC_ADDR, CAMERA_LDO_ENABLE,
                            CAMERA_LDO_MASK, CAMERA_LDO_MASK);
    }
  return ret;
}

int cores3_camera_initialize(void)
{
  static struct imgsensor_s *sensors[1];
  struct i2c_master_s *i2c = esp32s3_i2cbus_initialize(0);
  struct imgdata_s *data;
  uint8_t enabled_here = 0;
  bool reset_configured = false;
  const char *stage = "reset";
  int ret;

  if (i2c == NULL)
    {
      return -ENODEV;
    }

  /* Hold reset low while the three supplies and oscillator settle. */
  ret = cores3_set_bits(i2c, CAMERA_RESET_ADDR, 0x03, CAMERA_RESET, 0);
  if (ret >= 0)
    {
      ret = cores3_set_bits(i2c, CAMERA_RESET_ADDR, 0x13, CAMERA_RESET, CAMERA_RESET);
    }
  if (ret >= 0)
    {
      ret = cores3_set_bits(i2c, CAMERA_RESET_ADDR, 0x05, CAMERA_RESET, 0);
    }
  if (ret < 0)
    {
      goto error;
    }

  reset_configured = true;
  stage = "power";
  ret = camera_power(i2c, &enabled_here);
  if (ret >= 0)
    {
      ret = nxsig_usleep(20000);
    }
  if (ret < 0)
    {
      goto error;
    }

  stage = "release reset";
  ret = cores3_set_bits(i2c, CAMERA_RESET_ADDR, 0x03, CAMERA_RESET, CAMERA_RESET);
  if (ret >= 0)
    {
      ret = nxsig_usleep(50000);
    }
  if (ret < 0)
    {
      goto error;
    }

  stage = "capture controller";
  data = esp32s3_cam_initialize();
  if (data == NULL)
    {
      ret = -ENODEV;
      goto error;
    }

  stage = "sensor allocation";
  sensors[0] = gc0308_initialize(i2c, 320, 240);
  if (sensors[0] == NULL)
    {
      ret = -ENODEV;
      goto error;
    }

  stage = "sensor probe and registration";
  ret = capture_register("/dev/video0", data, sensors, 1);
  if (ret < 0)
    {
      kmm_free(sensors[0]);
      sensors[0] = NULL;
      goto error;
    }

  return OK;

error:
  syslog(LOG_ERR, "CoreS3 camera %s failed: %d\n", stage, ret);
  if (reset_configured &&
      cores3_set_bits(i2c, CAMERA_RESET_ADDR, 0x03, CAMERA_RESET, 0) < 0)
    {
      syslog(LOG_ERR, "CoreS3 camera reset cleanup failed\n");
    }
  if (enabled_here != 0 &&
      cores3_set_bits(i2c, CAMERA_PMIC_ADDR, CAMERA_LDO_ENABLE,
                      enabled_here, 0) < 0)
    {
      syslog(LOG_ERR, "CoreS3 camera power cleanup failed\n");
    }
  esp32s3_i2cbus_uninitialize(i2c);
  return ret;
}
