/* Translate the native LCD character-device ioctl ABI. */

#include <nuttx/config.h>

#ifdef CONFIG_LCD_DEV
#include <nuttx/lcd/lcd.h>
#include <nuttx/lcd/lcd_dev.h>
#include <sys/ioctl.h>

int display_lcd_info(int fd, uint16_t *width, uint16_t *height,
                     uint8_t *rgb565)
{
  struct fb_videoinfo_s video = {0};
  struct lcd_planeinfo_s plane = {0};
  int ret = ioctl(fd, LCDDEVIO_GETVIDEOINFO, (unsigned long)&video);
  if (ret < 0)
    {
      return ret;
    }

  ret = ioctl(fd, LCDDEVIO_GETPLANEINFO, (unsigned long)&plane);
  if (ret < 0)
    {
      return ret;
    }

  *width = video.xres;
  *height = video.yres;
  *rgb565 = video.fmt == FB_FMT_RGB16_565 && video.nplanes == 1 &&
            plane.bpp == 16 && (plane.putarea != NULL || plane.putrun != NULL);
  return 0;
}

int display_lcd_power_on(int fd)
{
  return ioctl(fd, LCDDEVIO_SETPOWER, (unsigned long)LCD_FULL_ON);
}

int display_lcd_draw(int fd, uint16_t x, uint16_t y, uint16_t end_x,
                     uint16_t end_y, uint16_t stride, const uint16_t *pixels)
{
  const struct lcddev_area_s area =
    {
      .row_start = y,
      .row_end = end_y,
      .col_start = x,
      .col_end = end_x,
      .stride = stride,
      /* LCDDEVIO_PUTAREA's buffer is read-only by its lower-half contract. */
      .data = (uint8_t *)pixels,
    };

  return ioctl(fd, LCDDEVIO_PUTAREA, (unsigned long)&area);
}
#endif
