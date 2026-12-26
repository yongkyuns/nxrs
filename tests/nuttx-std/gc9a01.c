/* Execute the patched LCD lower half with the real NuttX SPI and LCD
 * declarations. The SPI model decodes independent RGB565 wire pixels.
 */
#include <assert.h>
#include <errno.h>
#include <stdbool.h>
#include <stdint.h>
#include <stdio.h>
#include <string.h>
#include <sys/types.h>

typedef uint32_t useconds_t;

#define FAR
#define CODE
#define OK 0
#define DEBUGASSERT(condition) assert(condition)
#define lcdinfo(...) ((void)0)
#define ginfo(...) ((void)0)
#define CONFIG_SPI_CMDDATA 1
#ifndef LEGACY_SPI
#define CONFIG_SPI_EXCHANGE 1
#define CONFIG_SPI_EXCHANGE_CHECKED 1
#endif
#define CONFIG_LCD_GC9A01 1
#define CONFIG_LCD_GC9A01_XRES 240
#define CONFIG_LCD_GC9A01_YRES 240
#define CONFIG_LCD_GC9A01_XOFFSET 0
#define CONFIG_LCD_GC9A01_YOFFSET 0
#ifndef CONFIG_LCD_GC9A01_BPP
#define CONFIG_LCD_GC9A01_BPP 16
#endif
#define CONFIG_LCD_GC9A01_FREQUENCY 8000000
#define CONFIG_LCD_MAXPOWER 8
#ifndef MODEL_READABLE
#define CONFIG_LCD_NOGETRUN 1
#endif
#define CONFIG_LCD_PORTRAIT 1

#include "gc9a01-public-contract.h"
#include "lcd-spi-contract.h"
#include "lcd-contract.h"
#include "gc9a01-registers.h"

static uint16_t panel[240][240];
static bool locked, selected, command, reject_lock, reject_dc;
static unsigned commands, data_chunks, locks, selects, waits, exchanges;
static unsigned fail_at, bits;
static uint8_t last_cmd;
static unsigned x0, x1, y0, y1, x, y;

static int model_lock(struct spi_dev_s *dev, bool lock)
{
  (void)dev;
  if (lock && reject_lock)
    return -EBUSY;
  assert(locked != lock && !selected);
  locked = lock;
  if (lock)
    locks++;
  return 0;
}

static void model_select(struct spi_dev_s *dev, uint32_t id, bool active)
{
  (void)dev;
  assert(locked && selected != active && id == SPIDEV_DISPLAY(0));
  selected = active;
  if (active)
    selects++;
}

static void model_mode(struct spi_dev_s *dev, enum spi_mode_e mode)
{ (void)dev; assert(locked && mode == SPIDEV_MODE0); }

static void model_bits(struct spi_dev_s *dev, int nbits)
{ (void)dev; assert(locked && nbits == 8); bits = nbits; }

static uint32_t model_frequency(struct spi_dev_s *dev, uint32_t frequency)
{ (void)dev; assert(locked && frequency == 8000000); return frequency; }

static int model_cmddata(struct spi_dev_s *dev, uint32_t id, bool cmd)
{
  (void)dev;
  assert(locked && selected && id == SPIDEV_DISPLAY(0));
  if (reject_dc)
    return -EIO;
  command = cmd;
  return 0;
}

static int model_exchange(struct spi_dev_s *dev, const void *tx, void *rx,
                          size_t nwords)
{
  const uint8_t *data = tx;
  (void)dev;
  assert(locked && selected && bits == 8 && tx && !rx && nwords);
  exchanges++;
  if (exchanges == fail_at)
    return -ETIMEDOUT;

  if (command)
    {
      assert(nwords == 1);
      last_cmd = data[0];
      commands++;
      if (last_cmd == GC9A01_RAMWR)
        {
          x = x0;
          y = y0;
        }
    }
  else if (last_cmd == GC9A01_CASET || last_cmd == GC9A01_RASET)
    {
      assert(nwords == 4);
      unsigned start = data[0] * 256u + data[1];
      unsigned end = data[2] * 256u + data[3];
      assert(start <= end && end < 240);
      if (last_cmd == GC9A01_CASET)
        {
          x0 = start;
          x1 = end;
        }
      else
        {
          y0 = start;
          y1 = end;
        }
    }
  else if (last_cmd == GC9A01_RAMWR)
    {
      assert(nwords <= 256 && nwords % 2 == 0);
      data_chunks++;
      for (unsigned i = 0; i < nwords; i += 2)
        {
          assert(x <= x1 && y <= y1);
          panel[y][x] = (uint16_t)data[i] * 256u + data[i + 1];
          if (++x > x1)
            {
              x = x0;
              y++;
            }
        }
    }
  return 0;
}

#ifdef LEGACY_SPI
static void model_sendblock(struct spi_dev_s *dev, const void *tx, size_t n)
{ assert(model_exchange(dev, tx, NULL, n) == 0); }
static void model_recvblock(struct spi_dev_s *dev, void *rx, size_t n)
{ (void)dev; (void)rx; (void)n; assert(false); }
#else
static void model_legacy_exchange(struct spi_dev_s *dev, const void *tx,
                                  void *rx, size_t n)
{ (void)dev; (void)tx; (void)rx; (void)n; assert(false); }
#endif

static const struct spi_ops_s ops =
{
  .lock = model_lock,
  .select = model_select,
  .setfrequency = model_frequency,
  .setmode = model_mode,
  .setbits = model_bits,
  .cmddata = model_cmddata,
#ifdef LEGACY_SPI
  .sndblock = model_sendblock,
  .recvblock = model_recvblock,
#else
  .exchange = model_legacy_exchange,
  .exchange_checked = model_exchange,
#endif
};

static void nxsched_usleep(useconds_t us)
{ assert(!locked && !selected && us == 120000); waits++; }

#include "gc9a01-implementation.h"

#ifndef MODEL_READABLE
static void check_read_only_ioctls(struct lcd_dev_s *dev,
                                    struct lcd_planeinfo_s plane);
#endif

int main(void)
{
  struct spi_dev_s spi = {.ops = &ops};
  struct lcd_planeinfo_s plane = {0};
  struct fb_videoinfo_s video = {0};
#ifndef LEGACY_SPI
  fail_at = 1;
  assert(gc9a01_lcdinitialize(&spi) == NULL && !locked && !selected);
  assert(waits == 0 && commands == 0);
  fail_at = exchanges + 6;
  assert(gc9a01_lcdinitialize(&spi) == NULL && !locked && !selected);
  assert(waits == 1 && data_chunks == 0);
  waits = 0;
  fail_at = 0;
#endif
  struct lcd_dev_s *dev = gc9a01_lcdinitialize(&spi);
  assert(dev && !locked && !selected && waits == 3);
  assert(data_chunks == 450 && y == 240);
  for (unsigned row = 0; row < 240; row++)
    for (unsigned col = 0; col < 240; col++)
      assert(panel[row][col] == 0xffff);

  assert(dev->getvideoinfo(dev, &video) == 0);
  assert(video.xres == 240 && video.yres == 240 && video.nplanes == 1);
  assert(video.fmt == FB_FMT_RGB16_565);
  assert(dev->getplaneinfo(dev, 0, &plane) == 0 && plane.bpp == 16);
  assert(dev->getpower(dev) == LCD_FULL_ON);
#ifdef MODEL_READABLE
  uint16_t aligned[2];
  unsigned prior = exchanges;
  assert(plane.getrun(dev, 0, 0, (uint8_t *)aligned + 1, 1) == -EINVAL);
  assert(exchanges == prior);
#else
  assert(!plane.getrun);
  check_read_only_ioctls(dev, plane);
#endif

  const uint16_t run[] = {0xf800, 0x07e0, 0x001f};
  unsigned before = locks;
  assert(plane.putrun(dev, 12, 23, (const uint8_t *)run, 3) == 0);
  assert(locks == before + 1 && !locked && !selected);
  assert(panel[12][23] == 0xf800 && panel[12][24] == 0x07e0 &&
         panel[12][25] == 0x001f && panel[12][26] == 0xffff);

  const uint16_t strided[] = {0x1234, 0xabcd, 0xdead,
                              0x5678, 0xfedc, 0xbeef};
  assert(plane.putarea(dev, 20, 21, 30, 31,
                       (const uint8_t *)strided, 6) == 0);
  assert(panel[20][30] == 0x1234 && panel[20][31] == 0xabcd);
  assert(panel[21][30] == 0x5678 && panel[21][31] == 0xfedc);
  assert(panel[20][32] == 0xffff && panel[21][32] == 0xffff);

  uint16_t strip[240 * 8];
  for (unsigned i = 0; i < 240 * 8; i++)
    strip[i] = (uint16_t)i;
  unsigned old_chunks = data_chunks, old_selects = selects;
#ifndef LEGACY_SPI
  /* Five command/parameter exchanges before the first pixel chunk.
   * Let one chunk finish and then fail the next.
   */
  fail_at = exchanges + 7;
  assert(plane.putarea(dev, 100, 107, 0, 239,
                      (const uint8_t *)strip, 480) == -ETIMEDOUT);
  assert(!locked && !selected && data_chunks == old_chunks + 1);
  assert(panel[100][127] == 127 && panel[100][128] == 0xffff);
  fail_at = 0;
  old_chunks = data_chunks;
  old_selects = selects;
#endif
  assert(plane.putarea(dev, 100, 107, 0, 239,
                       (const uint8_t *)strip, 480) == 0);
  assert(data_chunks == old_chunks + 15 && selects == old_selects + 1);
  for (unsigned i = 0; i < 240 * 8; i++)
    assert(strip[i] == i && panel[100 + i / 240][i % 240] == i);

  before = exchanges;
  assert(plane.putrun(dev, 240, 0, (const uint8_t *)run, 3) == -EINVAL);
  assert(plane.putrun(dev, 0, 239, (const uint8_t *)run, 3) == -EINVAL);
  assert(plane.putarea(dev, 0, 1, 0, 1,
                       (const uint8_t *)strided, 3) == -EINVAL);
  reject_lock = true;
  assert(plane.putrun(dev, 0, 0, (const uint8_t *)run, 3) == -EBUSY);
  reject_lock = false;
  reject_dc = true;
  assert(plane.putrun(dev, 0, 0, (const uint8_t *)run, 3) == -EIO);
  assert(!locked && !selected && before == exchanges);
  reject_dc = false;
#ifndef LEGACY_SPI
  fail_at = exchanges + 1;
  assert(dev->setpower(dev, 0) == -ETIMEDOUT);
  assert(dev->getpower(dev) == -EIO);
  fail_at = 0;
  assert(dev->setpower(dev, LCD_FULL_ON) == 0);
  assert(dev->getpower(dev) == LCD_FULL_ON);
  fail_at = exchanges + 2;
  assert(dev->setpower(dev, 0) == -ETIMEDOUT);
  assert(dev->getpower(dev) == -EIO);
  fail_at = 0;
#endif
  assert(dev->setpower(dev, 0) == 0 && dev->getpower(dev) == 0);
  assert(!locked && !selected);
  puts("GC9A01 RGB565 checked wire, bounded chunks and LCDDEV reads passed");
  return 0;
}

#ifndef MODEL_READABLE
#define LCDDEVIO_GETRUN 1
#define LCDDEVIO_GETAREA 2
struct lcddev_dev_s
{
  struct lcd_planeinfo_s planeinfo;
  struct lcd_dev_s *lcd_ptr;
};

static int model_read_ioctl(struct lcddev_dev_s *priv, int cmd, unsigned long arg)
{
  int ret = OK;
  switch (cmd)
    {
#include "lcddev-read-cases.h"
      default: assert(false);
    }
  return ret;
}

static void check_read_only_ioctls(struct lcd_dev_s *dev,
                                    struct lcd_planeinfo_s plane)
{
  struct lcddev_dev_s priv = {.planeinfo = plane, .lcd_ptr = dev};
  uint8_t data[4] = {0};
  struct lcddev_run_s run = {.row = 0, .col = 0, .npixels = 2, .data = data};
  struct lcddev_area_s area =
    {.row_start = 0, .row_end = 0, .col_start = 0, .col_end = 1, .data = data};
  assert(model_read_ioctl(&priv, LCDDEVIO_GETRUN, (unsigned long)&run) == -ENOSYS);
  assert(model_read_ioctl(&priv, LCDDEVIO_GETAREA, (unsigned long)&area) == -ENOSYS);
}
#endif
