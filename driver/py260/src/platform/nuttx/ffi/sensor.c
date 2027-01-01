/* SPDX-License-Identifier: Apache-2.0
 * Translate NuttX imgsensor and I2C types to the Rust PY260 driver.
 */

#include <nuttx/config.h>
#include <nuttx/i2c/i2c_master.h>
#include <nuttx/signal.h>
#include <nuttx/video/imgsensor.h>
#include <nuttx/video/video.h>
#include <errno.h>
#include <stdint.h>

#define PY260_I2C_FREQUENCY 100000
#define PY260_WIDTH 320
#define PY260_HEIGHT 240
#define PY260_NOMINAL_FPS 15

extern int py260_probe(void *bus);
extern int py260_init(void *bus);
extern void py260_uninit(void);
extern int py260_start(void);
extern void py260_stop(void);
extern uint8_t py260_quality(void);
extern int py260_set_quality(void *bus, int quality);

/* A single static lower half, registered by the BSP with its own bus. */

static FAR struct i2c_master_s *g_bus;

int py260_i2c_transfer(FAR void *bus, uint8_t address,
                       FAR const uint8_t *write, size_t write_len,
                       FAR uint8_t *read, size_t read_len)
{
  struct i2c_msg_s msgs[2];
  int count = 0;

  if (write_len != 0)
    {
      msgs[count++] = (struct i2c_msg_s)
        {
          .frequency = PY260_I2C_FREQUENCY,
          .addr = address,
          .flags = read_len ? I2C_M_NOSTOP : 0,
          .buffer = (FAR uint8_t *)write,
          .length = write_len
        };
    }

  if (read_len != 0)
    {
      msgs[count++] = (struct i2c_msg_s)
        {
          .frequency = PY260_I2C_FREQUENCY,
          .addr = address,
          .flags = I2C_M_READ,
          .buffer = read,
          .length = read_len
        };
    }

  return count ? I2C_TRANSFER((FAR struct i2c_master_s *)bus, msgs, count) : 0;
}

int py260_wait_ms(uint32_t ms)
{
  return nxsig_usleep(ms * 1000);
}

static int status(int code)
{
  switch (code)
    {
      case 1: return -EINVAL;
      case 2: return -ENODEV;
      case 3: return -EBUSY;
      case 4: return -EPIPE;
      default: return code;
    }
}

static bool is_available(FAR struct imgsensor_s *sensor)
{
  return py260_probe(g_bus) == 0;
}

static int init(FAR struct imgsensor_s *sensor)
{
  return status(py260_init(g_bus));
}

static int uninit(FAR struct imgsensor_s *sensor)
{
  py260_uninit();
  return OK;
}

static FAR const char *name(FAR struct imgsensor_s *sensor)
{
  return "PY260";
}

static int validate(FAR struct imgsensor_s *sensor,
                    imgsensor_stream_type_t type, uint8_t count,
                    FAR imgsensor_format_t *formats,
                    FAR imgsensor_interval_t *interval)
{
  if (count != 1 || formats == NULL || interval == NULL ||
      formats[0].width != PY260_WIDTH ||
      formats[0].height != PY260_HEIGHT ||
      formats[0].pixelformat != IMGSENSOR_PIX_FMT_JPEG ||
      interval->numerator == 0 ||
      (uint64_t)interval->numerator * PY260_NOMINAL_FPS !=
      interval->denominator)
    {
      return -EINVAL;
    }

  return OK;
}

static int start(FAR struct imgsensor_s *sensor,
                 imgsensor_stream_type_t type, uint8_t count,
                 FAR imgsensor_format_t *formats,
                 FAR imgsensor_interval_t *interval)
{
  int ret = validate(sensor, type, count, formats, interval);
  return ret < 0 ? ret : status(py260_start());
}

static int stop(FAR struct imgsensor_s *sensor, imgsensor_stream_type_t type)
{
  py260_stop();
  return OK;
}

static int interval(FAR struct imgsensor_s *sensor,
                    imgsensor_stream_type_t type,
                    FAR imgsensor_interval_t *value)
{
  if (value == NULL)
    {
      return -EINVAL;
    }

  value->numerator = 1;
  value->denominator = PY260_NOMINAL_FPS;
  return OK;
}

static int supported(FAR struct imgsensor_s *sensor, uint32_t id,
                     FAR imgsensor_supported_value_t *value)
{
  if (id != IMGSENSOR_ID_JPEG_QUALITY)
    {
      return -ENOTSUP;
    }

  if (value == NULL)
    {
      return -EINVAL;
    }

  value->type = IMGSENSOR_CTRL_TYPE_INTEGER;
  value->u.range.minimum = 1;
  value->u.range.maximum = 100;
  value->u.range.step = 1;
  value->u.range.default_value = 81;
  return OK;
}

static int get(FAR struct imgsensor_s *sensor, uint32_t id,
               uint32_t size, FAR imgsensor_value_t *value)
{
  if (id != IMGSENSOR_ID_JPEG_QUALITY)
    {
      return -ENOTSUP;
    }

  if (value == NULL)
    {
      return -EINVAL;
    }

  value->value32 = py260_quality();
  return OK;
}

static int set(FAR struct imgsensor_s *sensor, uint32_t id,
               uint32_t size, imgsensor_value_t value)
{
  if (id != IMGSENSOR_ID_JPEG_QUALITY)
    {
      return -ENOTSUP;
    }

  return status(py260_set_quality(g_bus, value.value32));
}

static const struct imgsensor_ops_s g_ops =
{
  .is_available = is_available,
  .init = init,
  .uninit = uninit,
  .get_driver_name = name,
  .validate_frame_setting = validate,
  .start_capture = start,
  .stop_capture = stop,
  .get_frame_interval = interval,
  .get_supported_value = supported,
  .get_value = get,
  .set_value = set
};

static const struct v4l2_fmtdesc g_formats[] =
{
  { .pixelformat = V4L2_PIX_FMT_JPEG, .description = "JPEG" }
};

static const struct v4l2_frmsizeenum g_sizes[] =
{
  { .pixel_format = V4L2_PIX_FMT_JPEG, .type = V4L2_FRMSIZE_TYPE_DISCRETE,
    .discrete = { .width = PY260_WIDTH, .height = PY260_HEIGHT } }
};

static const struct v4l2_frmivalenum g_intervals[] =
{
  { .pixel_format = V4L2_PIX_FMT_JPEG, .width = PY260_WIDTH,
    .height = PY260_HEIGHT, .type = V4L2_FRMIVAL_TYPE_DISCRETE,
    .discrete = { .numerator = 1, .denominator = PY260_NOMINAL_FPS } }
};

static struct imgsensor_s g_sensor =
{
  .ops = &g_ops,
  .fmtdescs_num = 1,
  .fmtdescs = g_formats,
  .frmsizes_num = 1,
  .frmsizes = g_sizes,
  .frmintervals_num = 1,
  .frmintervals = g_intervals
};

FAR struct imgsensor_s *py260_imgsensor_initialize(FAR struct i2c_master_s *bus)
{
  if (bus == NULL || g_bus != NULL)
    {
      return NULL;
    }

  g_bus = bus;
  return &g_sensor;
}

void py260_imgsensor_forget(void)
{
  g_bus = NULL;
}
