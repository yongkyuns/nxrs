/* Real MX25R MTD code against a status/command model. */
#include <assert.h>
#include <stdbool.h>
#include <stdint.h>
#include <inttypes.h>
#include <stdlib.h>
#include <string.h>
#include <errno.h>
#include <sys/types.h>
#include <time.h>
#include <limits.h>

#define FAR
#define CODE
#define OK 0
#define DEBUGASSERT assert
#define finfo(...) ((void)0)
#define ferr(...) ((void)0)
#define UNUSED(x) ((void)(x))
#define MSEC2TICK(ms) (ms)
#define CONFIG_MX25RXX_QSPIMODE QSPIDEV_MODE0
#define CONFIG_MX25RXX_QSPI_READ_FREQUENCY 8000000
#define CONFIG_MX25RXX_QSPI_FREQUENCY 8000000
#define MTDIOC_GEOMETRY 1
#define MTDIOC_BULKERASE 2
#define MTDIOC_ERASESTATE 3
#define BIOC_PARTINFO 4
#ifndef NAME_MAX
#define NAME_MAX 255
#endif

#include "mx25rxx-api.h"
#include "mx25rxx-mtd.h"
#include "mx25rxx-partition.h"

static clock_t now, complete_at;
static uint8_t status, media_flags, flash[8192];
static unsigned commands, writes, erases, sleeps;
static bool locked, deny_lock, stuck, fail_write, media_fail;
static uint16_t fail_command;
static int read_error;
static unsigned allocations;

static clock_t clock_systime_ticks(void) { return now; }
static int nxsched_usleep(unsigned interval)
{
  assert(interval > 0);
  now += (interval + 999) / 1000;
  sleeps++;
  return 0;
}
static void *kmm_zalloc(size_t n) { ++allocations; return calloc(1, n); }
static void kmm_free(void *p) { --allocations; free(p); }

#include "mx25rxx-implementation.h"

static int lock_bus(struct qspi_dev_s *dev, bool acquire)
{
  if (acquire && deny_lock) return -EBUSY;
  assert(locked != acquire);
  locked = acquire;
  return 0;
}
static void mode(struct qspi_dev_s *d, enum qspi_mode_e m) { assert(locked); }
static void bits(struct qspi_dev_s *d, int n) { assert(locked && n == 8); }
static uint32_t frequency(struct qspi_dev_s *d, uint32_t hz)
{ assert(locked); return hz; }
static void *allocate(struct qspi_dev_s *d, size_t n) { return kmm_zalloc(n); }
static void release(struct qspi_dev_s *d, void *p) { kmm_free(p); }

static void begin_mutation(void)
{
  assert(status & MX25R_SR_WEL);
  status |= MX25R_SR_WIP;
  complete_at = now + 3;
}

static int command(struct qspi_dev_s *d, struct qspi_cmdinfo_s *cmd)
{
  assert(locked);
  ++commands;
  if (cmd->cmd == fail_command) return -EIO;

  uint8_t *bytes = cmd->buffer;
  if ((status & MX25R_SR_WIP) && now >= complete_at && !stuck)
    status &= ~(MX25R_SR_WIP | MX25R_SR_WEL);

  switch (cmd->cmd)
    {
      case MX25R_RDID:
        bytes[0] = 0xc2; bytes[1] = 0x28; bytes[2] = 0x17;
        break;
      case MX25R_RDSR: bytes[0] = status; break;
      case MX25R_RDSCUR: bytes[0] = media_flags; break;
      case MX25R_RDCR: memset(bytes, 0, cmd->buflen); break;
      case MX25R_WREN:
        assert(!(status & MX25R_SR_WIP));
        status |= MX25R_SR_WEL;
        break;
      case MX25R_WRDI:
        assert(!(status & MX25R_SR_WIP));
        status &= ~MX25R_SR_WEL;
        break;
      case MX25R_WRSR:
        begin_mutation();
        status |= MX25R_SR_QE;
        break;
      case MX25R_SE:
        assert(cmd->addr + 4096 <= sizeof(flash));
        begin_mutation();
        if (media_fail) media_flags |= MX25RXX_E_FAIL;
        else
          {
            media_flags &= ~MX25RXX_E_FAIL;
            memset(flash + cmd->addr, 0xff, 4096);
          }

        ++erases;
        break;
      case MX25R_CE:
        begin_mutation();
        memset(flash, 0xff, sizeof(flash));
        ++erases;
        break;
      default: assert(false);
    }
  return 0;
}

static int memory(struct qspi_dev_s *d, struct qspi_meminfo_s *mem)
{
  assert(locked && !(status & MX25R_SR_WIP));
  assert(mem->addr + mem->buflen <= sizeof(flash));
  if (QSPIMEM_ISWRITE(mem->flags))
    {
      begin_mutation();
      ++writes;
      if (fail_write) return -EIO;
      if (media_fail)
        {
          media_flags |= MX25RXX_P_FAIL;
          return 0;
        }

      media_flags &= ~MX25RXX_P_FAIL;
      for (uint32_t i = 0; i < mem->buflen; i++)
        flash[mem->addr + i] &= ((uint8_t *)mem->buffer)[i];
    }
  else
    {
      if (read_error) return read_error;
      memcpy(mem->buffer, flash + mem->addr, mem->buflen);
    }
  return 0;
}

int main(void)
{
  static const struct qspi_ops_s ops =
    { .lock = lock_bus, .setfrequency = frequency, .setmode = mode,
      .setbits = bits, .command = command, .memory = memory,
      .alloc = allocate, .free = release };
  struct qspi_dev_s bus = { .ops = &ops };
  memset(flash, 0xff, sizeof(flash));

  fail_command = MX25R_RDID;
  assert(mx25rxx_initialize(&bus, true) == NULL && !allocations && !locked);
  fail_command = 0;
  deny_lock = true;
  assert(mx25rxx_initialize(&bus, true) == NULL && !allocations && !locked);
  deny_lock = false;
  struct mtd_dev_s *mtd = mx25rxx_initialize(&bus, true);
  assert(mtd && !locked && !(status & (MX25R_SR_WIP | MX25R_SR_WEL)));

  struct mtd_geometry_s geo;
  assert(mtd->ioctl(mtd, MTDIOC_GEOMETRY, (uintptr_t)&geo) == 0);
  uint8_t buf[512], expected[512];
  memset(buf, 0x3a, sizeof(buf));
  memcpy(expected, buf, sizeof(buf));
  unsigned old = sleeps;
  assert(mtd->bwrite(mtd, 0, 1, buf) == 1 && sleeps > old);
  assert(mtd->bread(mtd, 0, 1, buf) == 1);
  assert(!memcmp(buf, expected, geo.blocksize));

  old = commands;
  deny_lock = true;
  assert(mtd->read(mtd, 0, 1, buf) == -EBUSY && commands == old);
  deny_lock = false;
  assert(mtd->read(mtd, 8 * 1024 * 1024, 1, buf) == -EINVAL);
  assert(mtd->bwrite(mtd, -1, 1, buf) == -EINVAL);
  assert(mtd->erase(mtd, geo.neraseblocks, 1) == -EINVAL);

#ifdef CONFIG_MX25RXX_SECTOR512
  /* A cache miss must preserve the native cancellation, not fabricate EIO. */
  read_error = -ECANCELED;
  assert(mtd->bwrite(mtd, 8, 1, buf) == -ECANCELED && !locked);
  assert(mtd->erase(mtd, 8, 1) == -ECANCELED && !locked);
  read_error = 0;
#endif

  fail_command = MX25R_WREN;
  unsigned before_write = writes;
  assert(mtd->bwrite(mtd, 1, 1, buf) < 0 && writes == before_write);
  fail_command = 0;
  assert(mtd->read(mtd, 0, 1, buf) == 1 && !locked);

  fail_command = MX25R_SE;
  unsigned before_erase = erases;
  assert(mtd->erase(mtd, 0, 1) < 0 && erases == before_erase);
  fail_command = 0;
  assert(mtd->read(mtd, 0, 1, buf) == 1 && !locked);

  fail_write = true;
  assert(mtd->bwrite(mtd, 0, 1, buf) < 0 && !locked);
  assert(mtd->read(mtd, 0, 1, buf) == -EBUSY);
  now += 10;
  fail_write = false;
  assert(mtd->read(mtd, 0, 1, buf) == 1);

  media_fail = true;
  assert(mtd->bwrite(mtd, 0, 1, buf) == -EIO && !locked);
  assert(mtd->erase(mtd, 0, 1) == -EIO && !locked);
  media_fail = false;
  assert(mtd->erase(mtd, 0, 1) == 1 && !locked);
  assert(mtd->bwrite(mtd, 0, 1, buf) == 1 && !locked);

  stuck = true;
  clock_t start = now;
  assert(mtd->erase(mtd, 0, 1) == -ETIMEDOUT && !locked);
  assert(now - start >= 500 && now - start <= 520);
  assert(mtd->read(mtd, 0, 1, buf) == -EBUSY);
  stuck = false;
  assert(mtd->read(mtd, 0, 1, buf) == 1 && !locked);

  struct mx25rxx_dev_s *priv = (struct mx25rxx_dev_s *)mtd;
#ifdef CONFIG_MX25RXX_SECTOR512
  release(&bus, priv->sector);
#endif
  release(&bus, priv->cmdbuf);
  kmm_free(priv);
  assert(!allocations);
  return 0;
}
