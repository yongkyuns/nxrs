/* Native MTD partition model shared by range and board registration tests.
 * All parent requests retain their original units.
 */
#include <assert.h>
#include <errno.h>
#include <stdbool.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/types.h>

/* Pinned NuttX uses signed 32-bit off_t unless FS_LARGEFILE is selected. */
#ifdef TEST_LARGEFILE
#  define off_t int64_t
#else
#  define off_t int32_t
#endif
#define FAR
#define CODE
#define OK 0
#define DEBUGASSERT assert
#define ferr(...) ((void)0)
#define _err(...) ((void)0)
#define _info(...) ((void)0)
#define NAME_MAX 32
#define CONFIG_MTD_BYTE_WRITE 1
#define MTDIOC_GEOMETRY 1
#define BIOC_PARTINFO 2
#define BIOC_XIPBASE 3
#define MTDIOC_BULKERASE 4
#define MTDIOC_ERASESECTORS 5
#define MTD_IOCTL(d,c,a) ((d)->ioctl((d),(c),(a)))
#include "partition-mtd.h"
#include "partition-info.h"

static unsigned int allocations, fail_allocation;
static void *allocated[4];
static void *kmm_zalloc(size_t bytes)
{
  if (++allocations == fail_allocation) return NULL;
  assert(allocations <= 4);
  return allocated[allocations - 1] = calloc(1, bytes);
}
static void kmm_free(void *p)
{
  for (size_t i = 0; i < 4; i++)
    if (allocated[i] == p) allocated[i] = NULL;
  free(p);
}
static size_t copy_name(char *dest, const char *src, size_t size)
{
  size_t len = strlen(src);
  if (size) { size_t n = len < size - 1 ? len : size - 1;
    memcpy(dest, src, n); dest[n] = 0; }
  return len;
}
#define strlcpy copy_name
#include "partition-implementation.h"

static struct mtd_geometry_s geometry = {256, 4096, 2048, "MX25R6435F"};
static unsigned int calls;
static off_t last_start;
static size_t last_count;
static bool fail_geometry;
static int parent_erase(struct mtd_dev_s *dev, off_t start, size_t count)
{
  calls++; last_start = start; last_count = count;
  return count;
}
static ssize_t parent_read(struct mtd_dev_s *dev, off_t start, size_t count,
                           uint8_t *buffer)
{
  calls++; last_start = start; last_count = count;
  return count;
}
static ssize_t parent_write(struct mtd_dev_s *dev, off_t start, size_t count,
                            const uint8_t *buffer)
{
  calls++; last_start = start; last_count = count;
  return count;
}
static int parent_ioctl(struct mtd_dev_s *dev, int cmd, unsigned long arg)
{
  assert(cmd == MTDIOC_GEOMETRY);
  if (fail_geometry) return -EIO;
  *(struct mtd_geometry_s *)(uintptr_t)arg = geometry;
  return 0;
}
static struct mtd_dev_s parent = {
  .erase = parent_erase, .bread = parent_read, .bwrite = parent_write,
  .read = parent_read, .write = parent_write, .ioctl = parent_ioctl,
  .name = "nor",
};

