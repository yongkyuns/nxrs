#include "mtd-partition-model.h"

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

int main(void)
{
  struct mtd_dev_s *settings = mtd_partition(&parent, 0, 32);
  struct mtd_dev_s *raw = mtd_partition(&parent, 32, 32736);
  assert(settings && raw && allocations == 2);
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
  // Preserve the existing inward rounding of unaligned partitions.
  assert(mtd_partition(&parent, 1, 31) != NULL);
  geometry.blocksize = 0;
  assert(mtd_partition(&parent, 0, 32) == NULL);
  for (size_t i = 0; i < 4; i++) free(allocated[i]);
  return 0;
}
