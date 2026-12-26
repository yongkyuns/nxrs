#include "mtd-partition-model.h"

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
      struct partition_info_s info;
      assert(settings->ioctl(settings, BIOC_PARTINFO, (uintptr_t)&info) == 0);
      assert(info.startsector == 0 && info.numsectors == 32);
      assert(raw->ioctl(raw, BIOC_PARTINFO, (uintptr_t)&info) == 0);
      assert(info.startsector == 32 && info.numsectors == 32736);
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
