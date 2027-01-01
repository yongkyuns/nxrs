/* SPDX-License-Identifier: Apache-2.0
 * Translate NuttX imgsensor and I2C types to the profile-selected Rust sensor.
 */

#include <nuttx/config.h>
#include <nuttx/signal.h>
#include <nuttx/video/imgsensor.h>
#include <nuttx/video/video.h>
#include <errno.h>
#include <stdint.h>
#include <string.h>

struct sensor_methods
{
  int (*probe)(FAR const void *context);
  int (*init)(FAR const void *context);
  void (*uninit)(FAR const void *context);
  int (*start)(FAR const void *context);
  void (*stop)(FAR const void *context);
  uint8_t (*quality)(FAR const void *context);
  int (*set_quality)(FAR const void *context, uint8_t quality);
};

/* The video endpoint owns one configured native sensor. Its board registers
 * a static Rust context and typed callbacks before capture_register().
 */
static FAR const void *g_context;
static FAR const struct sensor_methods *g_methods;
static char g_name[32];
static uint16_t g_width, g_height, g_fps;
static uint32_t g_encoding;
static uint8_t g_quality;

int camera_sensor_wait_ms(uint32_t ms)
{
  if (ms > UINT32_MAX / 1000) return -EINVAL;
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
      case 5: return -EIO;
      default: return code;
    }
}

static bool is_available(FAR struct imgsensor_s *sensor)
{
  return g_methods->probe(g_context) == 0;
}

static int init(FAR struct imgsensor_s *sensor)
{
  return status(g_methods->init(g_context));
}

static int uninit(FAR struct imgsensor_s *sensor)
{
  g_methods->uninit(g_context);
  return OK;
}

static FAR const char *name(FAR struct imgsensor_s *sensor)
{
  return g_name;
}

static int validate(FAR struct imgsensor_s *sensor,
                    imgsensor_stream_type_t type, uint8_t count,
                    FAR imgsensor_format_t *formats,
                    FAR imgsensor_interval_t *interval)
{
  if (count != 1 || formats == NULL || interval == NULL ||
      formats[0].width != g_width ||
      formats[0].height != g_height ||
      formats[0].pixelformat != g_encoding ||
      interval->numerator == 0 ||
      (uint64_t)interval->numerator * g_fps !=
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
  return ret < 0 ? ret : status(g_methods->start(g_context));
}

static int stop(FAR struct imgsensor_s *sensor, imgsensor_stream_type_t type)
{
  g_methods->stop(g_context);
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
  value->denominator = g_fps;
  return OK;
}

static int supported(FAR struct imgsensor_s *sensor, uint32_t id,
                     FAR imgsensor_supported_value_t *value)
{
  if (id != IMGSENSOR_ID_JPEG_QUALITY || g_quality == 0)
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
  value->u.range.default_value = g_quality;
  return OK;
}

static int get(FAR struct imgsensor_s *sensor, uint32_t id,
               uint32_t size, FAR imgsensor_value_t *value)
{
  if (id != IMGSENSOR_ID_JPEG_QUALITY || g_quality == 0)
    {
      return -ENOTSUP;
    }

  if (value == NULL)
    {
      return -EINVAL;
    }

  value->value32 = g_methods->quality(g_context);
  return OK;
}

static int set(FAR struct imgsensor_s *sensor, uint32_t id,
               uint32_t size, imgsensor_value_t value)
{
  if (id != IMGSENSOR_ID_JPEG_QUALITY || g_quality == 0)
    {
      return -ENOTSUP;
    }

  if (value.value32 < 1 || value.value32 > 100) return -EINVAL;
  return status(g_methods->set_quality(g_context, (uint8_t)value.value32));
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

static struct v4l2_fmtdesc g_formats[1];
static struct v4l2_frmsizeenum g_sizes[1];
static struct v4l2_frmivalenum g_intervals[1];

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

FAR struct imgsensor_s *camera_sensor_adapter_bind(
  FAR const void *context, FAR const struct sensor_methods *methods,
  FAR const uint8_t *name, size_t name_len, uint16_t width, uint16_t height,
  uint16_t fps, uint8_t encoding, uint8_t quality)
{
  uint32_t pixel_format;
  FAR const char *description;

  if (context == NULL || methods == NULL || g_context != NULL ||
      name_len == 0 || name_len >= sizeof(g_name) ||
      width == 0 || height == 0 || fps == 0 || quality > 100)
    {
      return NULL;
    }

  switch (encoding)
    {
      case 0:
        pixel_format = V4L2_PIX_FMT_JPEG;
        g_encoding = IMGSENSOR_PIX_FMT_JPEG;
        description = "JPEG";
        break;
      case 1:
        pixel_format = V4L2_PIX_FMT_RGB565;
        g_encoding = IMGSENSOR_PIX_FMT_RGB565;
        description = "RGB565";
        break;
      case 2:
        pixel_format = V4L2_PIX_FMT_YUYV;
        g_encoding = IMGSENSOR_PIX_FMT_YUYV;
        description = "YUYV";
        break;
      default:
        return NULL;
    }

  memcpy(g_name, name, name_len);
  g_name[name_len] = '\0';
  g_width = width;
  g_height = height;
  g_fps = fps;
  g_quality = quality;
  g_formats[0].pixelformat = pixel_format;
  strcpy((char *)g_formats[0].description, description);
  g_sizes[0] = (struct v4l2_frmsizeenum)
    {
      .pixel_format = pixel_format, .type = V4L2_FRMSIZE_TYPE_DISCRETE,
      .discrete = { .width = width, .height = height }
    };
  g_intervals[0] = (struct v4l2_frmivalenum)
    {
      .pixel_format = pixel_format, .width = width, .height = height,
      .type = V4L2_FRMIVAL_TYPE_DISCRETE,
      .discrete = { .numerator = 1, .denominator = fps }
    };

  g_context = context;
  g_methods = methods;
  return &g_sensor;
}

void camera_sensor_adapter_forget(void)
{
  g_context = NULL;
  g_methods = NULL;
}
