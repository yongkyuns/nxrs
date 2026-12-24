/* SPDX-License-Identifier: MIT */
/* NOR fault fixture below the real NuttX NVS driver. All bytes are disposable. */
#include <errno.h>
#include <stdbool.h>
#include <stdint.h>
#include <string.h>
#include <nuttx/mtd/configdata.h>
#include <nuttx/mtd/mtd.h>
#include <nuttx/crc8.h>

#define ERASE 4096
#ifdef CONFIG_MTD_BYTE_WRITE
#define PROGRAM 256
#else
#define PROGRAM 16
#endif
#define SECTORS 2

static uint8_t flash[ERASE * SECTORS];
static unsigned int mutations;
static unsigned int cut;
static unsigned int erases;
static unsigned int reads;
static unsigned int read_cut;
static bool short_result;
static bool mounted;

static bool valid_span(off_t start, size_t count, size_t unit)
{
  return start >= 0 && (size_t)start <= sizeof(flash) / unit &&
         count <= sizeof(flash) / unit - (size_t)start;
}

static bool interrupted(void)
{
  return ++mutations == cut;
}

static int erase(struct mtd_dev_s *dev, off_t start, size_t count)
{
  if (!valid_span(start, count, ERASE))
    return -EINVAL;
  bool fail = interrupted();
  erases++;
  memset(flash + start * ERASE, 0xff, fail ? count * ERASE / 2 : count * ERASE);
  return fail ? -EIO : (int)count;
}

static ssize_t read_bytes(struct mtd_dev_s *dev, off_t offset, size_t count,
                          uint8_t *buffer)
{
  if (!valid_span(offset, count, 1))
    return -EINVAL;
  size_t actual = ++reads == read_cut ? count / 2 : count;
  memcpy(buffer, flash + offset, actual);
  return actual;
}

static ssize_t write_bytes(struct mtd_dev_s *dev, off_t offset, size_t count,
                           const uint8_t *buffer)
{
  if (!valid_span(offset, count, 1))
    return -EINVAL;
  bool fail = interrupted();
  size_t actual = fail ? count / 2 : count;
  for (size_t i = 0; i < actual; i++)
    {
      flash[offset + i] &= buffer[i];
    }
  return fail && !short_result ? -EIO : (ssize_t)actual;
}

static ssize_t bread(struct mtd_dev_s *dev, off_t start, size_t count,
                     uint8_t *buffer)
{
  if (!valid_span(start, count, PROGRAM))
    return -EINVAL;
  ssize_t result = read_bytes(dev, start * PROGRAM, count * PROGRAM, buffer);
  return result < 0 ? result : result / PROGRAM;
}

static ssize_t bwrite(struct mtd_dev_s *dev, off_t start, size_t count,
                      const uint8_t *buffer)
{
  if (!valid_span(start, count, PROGRAM))
    return -EINVAL;
  ssize_t result = write_bytes(dev, start * PROGRAM, count * PROGRAM, buffer);
  return result < 0 ? result : result / PROGRAM;
}

static int ioctl_flash(struct mtd_dev_s *dev, int command, unsigned long arg)
{
  switch (command)
    {
      case MTDIOC_GEOMETRY:
        {
          struct mtd_geometry_s *geo = (void *)arg;
          memset(geo, 0, sizeof(*geo));
          geo->blocksize = PROGRAM;
          geo->erasesize = ERASE;
          geo->neraseblocks = SECTORS;
          return 0;
        }
      case MTDIOC_ERASESTATE:
        *(uint8_t *)arg = 0xff;
        return 0;
      default:
        return -ENOTTY;
    }
}

static struct mtd_dev_s mtd =
{
  .erase = erase,
  .bread = bread,
  .bwrite = bwrite,
  .read = read_bytes,
#ifdef CONFIG_MTD_BYTE_WRITE
  .write = write_bytes,
#endif
  .ioctl = ioctl_flash,
  .name = "persistence-test",
};

/* Retire the mounted NVS owner and reconstruct its state from the same bytes.
 * All Rust files must be closed before calling this fixture operation. */
int persistence_mount(bool clear)
{
  if (mounted)
    {
      int ret = mtdconfig_unregister();
      if (ret < 0)
        return ret;
      mounted = false;
    }
  cut = 0;
  mutations = 0;
  erases = 0;
  reads = 0;
  read_cut = 0;
  if (clear)
    memset(flash, 0xff, sizeof(flash));
  int ret = mtdconfig_register(&mtd);
  mounted = ret == 0;
  return ret;
}

void persistence_arm(unsigned int step, bool short_write)
{
  mutations = 0;
  erases = 0;
  cut = step;
  short_result = short_write;
}

unsigned int persistence_mutations(void)
{
  return mutations;
}

unsigned int persistence_erases(void)
{
  return erases;
}

void persistence_arm_read(unsigned int step)
{
  reads = 0;
  read_cut = step;
}

unsigned int persistence_reads(void)
{
  return reads;
}

int persistence_corrupt(const uint8_t *bytes, size_t length)
{
  for (size_t i = 0; i + length <= sizeof(flash); i++)
    {
      if (memcmp(flash + i, bytes, length) == 0)
        {
          flash[i] ^= 1;
          return 0;
        }
    }
  return -ENOENT;
}

uint8_t persistence_crc(const uint8_t *bytes, size_t length)
{
  return crc8(bytes, length);
}
