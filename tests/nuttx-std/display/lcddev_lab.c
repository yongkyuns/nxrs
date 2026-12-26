/* Test-only headless LCD lower half. NuttX registers its normal /dev/lcd0
 * character driver during SIM bring-up. The model never bypasses LCDDEVIO.
 */
#include <nuttx/config.h>
#include <nuttx/lcd/lcd.h>
#include <errno.h>
#include <stdbool.h>
#include <string.h>

#define WIDTH 240
#define HEIGHT 240

static uint16_t g_pixels[HEIGHT][WIDTH];
static uint16_t g_run[WIDTH];
static int g_power;
static unsigned int g_draws;
static bool g_wrong_format;
static bool g_fail_next;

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

  g_draws++;
  if (g_fail_next)
    {
      g_fail_next = false;
      memcpy(&g_pixels[row_start][col_start], buffer, sizeof(uint16_t));
      return -EIO;
    }

  for (unsigned int row = row_start; row <= row_end; row++)
    {
      memcpy(&g_pixels[row][col_start], buffer, stride);
      buffer += stride;
    }

  return 0;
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

int board_lcd_initialize(void)
{
  return 0;
}

struct lcd_dev_s *board_lcd_getdev(int devno)
{
  return devno == 0 ? &g_dev : NULL;
}

void board_lcd_uninitialize(void)
{
}

void lcd_lab_reset(void)
{
  memset(g_pixels, 0, sizeof(g_pixels));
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
