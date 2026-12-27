/* Test-only headless LCD lower half. NuttX registers its normal /dev/lcd0
 * character driver during SIM bring-up. The model never bypasses LCDDEVIO.
 */
#include <nuttx/config.h>
#include <nuttx/lcd/lcd.h>
#include <errno.h>
#include <stdbool.h>
#include <stdlib.h>
#include <string.h>
#include <pthread.h>
#include <time.h>

#define WIDTH 240
#define HEIGHT 240

static uint16_t (*g_pixels)[WIDTH];
static bool g_owned_pixels;
static uint16_t g_run[WIDTH];
static int g_power;
static unsigned int g_draws;
static bool g_wrong_format;
static bool g_fail_next;
static pthread_mutex_t g_lock = PTHREAD_MUTEX_INITIALIZER;
static pthread_cond_t g_changed = PTHREAD_COND_INITIALIZER;

struct lcd_lab_pixel_s
{
  uint16_t x;
  uint16_t y;
  uint16_t value;
};

static int video_info(struct lcd_dev_s *dev, struct fb_videoinfo_s *info)
{
  *info = (struct fb_videoinfo_s)
    {
      .fmt = g_wrong_format ? FB_FMT_RGB8 : FB_FMT_RGB16_565,
      .xres = WIDTH,
      .yres = HEIGHT,
      .nplanes = 1,
    };
  return 0;
}

static int put_area(struct lcd_dev_s *dev, fb_coord_t row_start,
                    fb_coord_t row_end, fb_coord_t col_start,
                    fb_coord_t col_end, const uint8_t *buffer,
                    fb_coord_t stride)
{
  if (g_power != LCD_FULL_ON || row_start > row_end || row_end >= HEIGHT ||
      col_start > col_end || col_end >= WIDTH ||
      stride != (col_end - col_start + 1) * sizeof(uint16_t))
    {
      return -EINVAL;
    }

  int ret = pthread_mutex_lock(&g_lock);
  if (ret != 0)
    {
      return -ret;
    }

  g_draws++;
  if (g_fail_next)
    {
      g_fail_next = false;
      memcpy(&g_pixels[row_start][col_start], buffer, sizeof(uint16_t));
      ret = EIO;
    }
  else
    {
      for (unsigned int row = row_start; row <= row_end; row++)
        {
          memcpy(&g_pixels[row][col_start], buffer, stride);
          buffer += stride;
        }
    }

  pthread_cond_signal(&g_changed);
  pthread_mutex_unlock(&g_lock);
  return -ret;
}

static int plane_info(struct lcd_dev_s *dev, unsigned int plane,
                      struct lcd_planeinfo_s *info)
{
  if (plane != 0)
    {
      return -EINVAL;
    }

  *info = (struct lcd_planeinfo_s)
    {
      .putarea = put_area,
      .buffer = (uint8_t *)g_run,
      .bpp = 16,
      .dev = dev,
    };
  return 0;
}

static int get_power(struct lcd_dev_s *dev)
{
  return g_power;
}

static int set_power(struct lcd_dev_s *dev, int power)
{
  g_power = power;
  return 0;
}

static struct lcd_dev_s g_dev =
  {
    .getvideoinfo = video_info,
    .getplaneinfo = plane_info,
    .getpower = get_power,
    .setpower = set_power,
  };

int lcd_lab_set_storage(uint16_t *pixels)
{
  if (g_pixels != NULL || pixels == NULL)
    {
      return -EINVAL;
    }

  g_pixels = (uint16_t (*)[WIDTH])pixels;
  return 0;
}

int board_lcd_initialize(void)
{
  if (g_pixels == NULL)
    {
      g_pixels = calloc(HEIGHT, sizeof(*g_pixels));
      if (g_pixels == NULL)
        {
          return -ENOMEM;
        }
      g_owned_pixels = true;
    }
  return 0;
}

struct lcd_dev_s *board_lcd_getdev(int devno)
{
  return devno == 0 ? &g_dev : NULL;
}

void board_lcd_uninitialize(void)
{
  if (g_owned_pixels)
    {
      free(g_pixels);
    }
  g_pixels = NULL;
  g_owned_pixels = false;
}

void lcd_lab_reset(void)
{
  memset(g_pixels, 0, HEIGHT * sizeof(*g_pixels));
  g_draws = 0;
  g_power = 0;
  g_wrong_format = false;
  g_fail_next = false;
}

void lcd_lab_wrong_format(bool wrong)
{
  g_wrong_format = wrong;
}

void lcd_lab_fail_next(void)
{
  g_fail_next = true;
}

/* Wait for independently supplied expected pixels. The model signals updates
 * from the display task; the scenario task never polls the framebuffer.
 */
int lcd_lab_wait_pixels(const struct lcd_lab_pixel_s *pixels, size_t count,
                        unsigned int timeout_ms)
{
  struct timespec deadline;
  if (count == 0 || clock_gettime(CLOCK_REALTIME, &deadline) != 0)
    {
      return -EINVAL;
    }

  for (size_t i = 0; i < count; i++)
    {
      if (pixels[i].x >= WIDTH || pixels[i].y >= HEIGHT)
        {
          return -EINVAL;
        }
    }

  deadline.tv_sec += timeout_ms / 1000;
  deadline.tv_nsec += (timeout_ms % 1000) * 1000000;
  if (deadline.tv_nsec >= 1000000000)
    {
      deadline.tv_sec++;
      deadline.tv_nsec -= 1000000000;
    }

  int ret = pthread_mutex_lock(&g_lock);
  if (ret != 0)
    {
      return -ret;
    }

  while (ret == 0)
    {
      size_t i;
      for (i = 0; i < count; i++)
        {
          if (g_pixels[pixels[i].y][pixels[i].x] != pixels[i].value)
            {
              break;
            }
        }

      if (i == count)
        {
          break;
        }

      ret = pthread_cond_timedwait(&g_changed, &g_lock, &deadline);
    }

  pthread_mutex_unlock(&g_lock);
  return -ret;
}

int lcd_lab_check(void)
{
  static const uint16_t corner[3][2] = {{0xffff, 0xf81f}, {0x07ff, 0x1234},
                                         {0xabcd, 0x001f}};
  if (g_draws != 3)
    {
      return -1;
    }

  for (unsigned int row = 0; row < HEIGHT; row++)
    {
      for (unsigned int col = 0; col < WIDTH; col++)
        {
          uint16_t expected = 0;
          if (row < 8)
            {
              expected = col < 80 ? 0xf800 : col < 160 ? 0x07e0 : 0x001f;
            }
          else if (row >= 237 && col >= 238)
            {
              expected = corner[row - 237][col - 238];
            }

          if (g_pixels[row][col] != expected)
            {
              return -1;
            }
        }
    }

  return 0;
}
