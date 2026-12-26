/* Compile the actual patched MTD and DK board registration against a parent
 * geometry model. All parent requests retain their original units.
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

static struct mtd_dev_s *raw, *settings;
static int raw_error, settings_error, rollback_error;
static unsigned int attempts, rollbacks;
struct qspi_dev_s { int unused; };
static struct qspi_dev_s qspi;
struct qspi_dev_s *nrf53_qspi_initialize(int bus)
{
  assert(bus == 0); attempts++;
  return &qspi;
}
struct mtd_dev_s *mx25rxx_initialize(struct qspi_dev_s *dev, bool unprotect)
{
  assert(dev == &qspi && unprotect);
  return &parent;
}
int register_mtddriver(const char *path, struct mtd_dev_s *mtd,
                       mode_t mode, void *priv)
{
  assert(strcmp(path, "/dev/mtdqspi0") == 0 && raw == NULL);
  if (raw_error) return raw_error;
  raw = mtd;
  return 0;
}
int mtdconfig_register(struct mtd_dev_s *mtd)
{
  assert(raw != NULL && raw != &parent && mtd != &parent && mtd != raw);
  if (settings_error) return settings_error;
  settings = mtd;
  return 0;
}
int unregister_mtddriver(const char *path)
{
  assert(strcmp(path, "/dev/mtdqspi0") == 0 && raw != NULL);
  rollbacks++;
  raw = NULL; /* inode_remove unlinks even when the inode is busy. */
  return rollback_error;
}
#include "partition-board.h"

static void check_range(struct mtd_dev_s *dev)
{
  uint8_t data = 0;
  struct mtd_erase_s erase = {2045, 1};
  assert(dev->ioctl(dev, MTDIOC_ERASESECTORS, (uintptr_t)&erase) == 1);
  assert(last_start == 2047 && last_count == 1);
  assert(dev->erase(dev, 0, 1) == 1 && last_start == 2);
  assert(dev->bread(dev, 32735, 1, &data) == 1 && last_start == 32767);
  assert(dev->bwrite(dev, 0, 1, &data) == 1 && last_start == 32);
  assert(dev->read(dev, 2046 * 4096 - 1, 1, &data) == 1);
  assert(last_start == 2048 * 4096 - 1);
  assert(dev->write(dev, 0, 1, &data) == 1 && last_start == 8192);
  assert(dev->ioctl(dev, MTDIOC_BULKERASE, 0) == 2046 && last_start == 2);
  unsigned int before = calls;
  erase = (struct mtd_erase_s){UINT32_MAX - 1, 1}; /* wraps to parent zero */
  assert(dev->ioctl(dev, MTDIOC_ERASESECTORS, (uintptr_t)&erase) < 0);
  erase = (struct mtd_erase_s){2045, 2};
  assert(dev->ioctl(dev, MTDIOC_ERASESECTORS, (uintptr_t)&erase) < 0);
  assert(dev->ioctl(dev, MTDIOC_ERASESECTORS, 0) < 0);
  assert(dev->erase(dev, -1, 1) < 0 && dev->erase(dev, 0, SIZE_MAX) < 0);
  assert(dev->bread(dev, -1, 1, &data) < 0);
  assert(dev->bwrite(dev, 32735, 2, &data) < 0);
  assert(dev->read(dev, -1, 1, &data) < 0);
  assert(dev->write(dev, 2046 * 4096 - 1, 2, &data) < 0);
  assert(dev->read(dev, 1, SIZE_MAX, &data) < 0);
  assert(dev->erase(dev, 2046, 0) == 0);
  assert(dev->bread(dev, 32736, 0, &data) == 0);
  assert(dev->read(dev, 2046 * 4096, 0, &data) == 0);
  assert(calls == before);
}

int main(int argc, char **argv)
{
  assert(argc == 2);
  int expected = 0;
  const char *test = argv[1];
  if (strcmp(test, "nvs-multiple") == 0) expected = -EINVAL;
  if (strcmp(test, "geometry") == 0) { fail_geometry = true; expected = -EIO; }
  if (strcmp(test, "alignment") == 0) { geometry.erasesize = 3072; expected = -EINVAL; }
  if (strcmp(test, "small") == 0) { geometry.neraseblocks = 2; expected = -EINVAL; }
  if (strcmp(test, "division") == 0) { geometry.blocksize = 0; expected = -EINVAL; }
  if (strcmp(test, "overflow") == 0) { geometry.neraseblocks = UINT32_MAX; expected = -EINVAL; }
  if (strcmp(test, "alloc1") == 0) { fail_allocation = 1; expected = -ENOMEM; }
  if (strcmp(test, "alloc2") == 0) { fail_allocation = 2; expected = -ENOMEM; }
  if (strcmp(test, "raw") == 0) { raw_error = expected = -EEXIST; }
  if (strcmp(test, "settings") == 0) { settings_error = expected = -EIO; }
  if (strcmp(test, "rollback") == 0) { settings_error = -EIO; rollback_error = expected = -EBUSY; }
  assert(nrf53_mx25_initialize() == expected);
#ifdef HAVE_QSPI_CONFIG_PARTITION
  assert(attempts == 1 && nrf53_mx25_initialize() == -EALREADY && attempts == 1);
  if (expected == 0)
    {
      assert(raw && settings && allocations == 2 && rollbacks == 0);
      struct mtd_geometry_s geo;
      assert(settings->ioctl(settings, MTDIOC_GEOMETRY, (uintptr_t)&geo) == 0);
      assert(geo.neraseblocks == 2 && geo.erasesize == 4096);
      assert(raw->ioctl(raw, MTDIOC_GEOMETRY, (uintptr_t)&geo) == 0);
      assert(geo.neraseblocks == 2046 && geo.blocksize == 256);
      struct mtd_erase_s erase = {1, 1};
      assert(settings->ioctl(settings, MTDIOC_ERASESECTORS, (uintptr_t)&erase) == 1);
      assert(last_start == 1);
      erase = (struct mtd_erase_s){1, 2};
      unsigned int before = calls;
      assert(settings->ioctl(settings, MTDIOC_ERASESECTORS, (uintptr_t)&erase) < 0);
      assert(calls == before);
      check_range(raw);
      before = allocations;
      assert(mtd_partition(&parent, -1, 16) == NULL);
      assert(mtd_partition(&parent, PART_OFF_MAX, 16) == NULL);
      assert(allocations == before);
    }
  else
    {
      assert(raw == NULL && settings == NULL);
      assert(rollbacks == (unsigned int)(settings_error != 0));
      if (expected == -EINVAL || fail_geometry) assert(allocations == 0);
      assert(calls == 0);
    }
#else
  assert(raw == &parent && settings == NULL && allocations == 0);
#endif
  for (size_t i = 0; i < 4; i++) free(allocated[i]);
  return 0;
}
