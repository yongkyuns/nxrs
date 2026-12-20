/* SPDX-License-Identifier: Apache-2.0 */

#include <nuttx/config.h>
#include <nuttx/arch.h>
#include <nuttx/kmalloc.h>
#include <nuttx/video/gc0308.h>
#include <nuttx/video/v4l2_cap.h>
#include <errno.h>
#include "esp32s3_cam.h"
#include "esp32s3_i2c.h"
#include "cores3_i2c.h"

int cores3_camera_initialize(void)
{
  static struct imgsensor_s *sensors[1];
  struct i2c_master_s *i2c = esp32s3_i2cbus_initialize(0);
  struct imgdata_s *data;
  const uint8_t camera_reset = 1 << 0; /* AW9523 P1_0 */
  int ret;

  if (i2c == NULL)
    {
      return -ENODEV;
    }

  /* The board oscillator supplies XCLK. Reset only the camera while
   * preserving the other AW9523 outputs and directions.
   */

  ret = cores3_set_bits(i2c, 0x58, 0x03, camera_reset, 0);
  if (ret >= 0)
    {
      ret = cores3_set_bits(i2c, 0x58, 0x13, camera_reset, camera_reset);
    }
  if (ret >= 0)
    {
      ret = cores3_set_bits(i2c, 0x58, 0x05, camera_reset, 0);
    }
  if (ret >= 0)
    {
      up_mdelay(10);
      ret = cores3_set_bits(i2c, 0x58, 0x03, camera_reset, camera_reset);
    }
  if (ret < 0)
    {
      goto error;
    }

  up_mdelay(50);
  data = esp32s3_cam_initialize();
  if (data == NULL)
    {
      ret = -ENODEV;
      goto error;
    }

  sensors[0] = gc0308_initialize(i2c, 320, 240);
  if (sensors[0] == NULL)
    {
      ret = -ENODEV;
      goto error;
    }

  ret = capture_register("/dev/video0", data, sensors, 1);
  if (ret < 0)
    {
      kmm_free(sensors[0]);
      sensors[0] = NULL;
      goto error;
    }

  return OK;

error:
  esp32s3_i2cbus_uninitialize(i2c);
  return ret;
}
